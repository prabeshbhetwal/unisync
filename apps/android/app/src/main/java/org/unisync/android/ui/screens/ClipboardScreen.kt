package org.unisync.android.ui.screens

import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.ClipboardDownloadPolicy
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.otp.OtpHealthChecker
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.ClipActionRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.ClipCard
import org.unisync.android.ui.components.ClipDetailSheet
import org.unisync.android.ui.components.DeliveryReceiptSheet
import org.unisync.android.ui.components.EdgeTimeline
import org.unisync.android.ui.components.OtpClipCard
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.UniSyncFilterChips
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncSearchField
import org.unisync.android.ui.components.announced
import org.unisync.android.ui.state.AttachmentRequest
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.muteOtpSender
import org.unisync.android.ui.state.otpSender
import org.unisync.android.ui.state.spokenSummary
import org.unisync.android.ui.WorkspacePage
import org.unisync.android.ui.SyncClipMenu
import org.unisync.android.ui.state.ClipDropState
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.buildPeerDeliveryBreakdown
import org.unisync.android.ui.state.computeDeliveryReceiptState
import org.unisync.android.ui.state.isToday
import org.unisync.android.ui.state.maskOtpCode
import org.unisync.android.ui.theme.EdgeTimelineSide
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

internal data class FeedSection(val title: String, val items: List<PasteItem>)

internal fun buildSections(items: List<PasteItem>, nowMs: Long): List<FeedSection> {
    val pinned = items.filter { it.isPinned }
    val rest = items.filter { !it.isPinned }
    val (today, earlier) = rest.partition { isToday(it.copiedMs, nowMs) }
    return listOf(
        FeedSection("Pinned", pinned),
        FeedSection("Today", today),
        FeedSection("Earlier", earlier)
    ).filter { it.items.isNotEmpty() }
}

/** Tab 1 — search, filter chips, swipeable sectioned clip feed, detail sheet, undo (DESIGN.md §10.3). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ClipboardScreen(
    items: List<PasteItem>,
    status: EngineStatus?,
    query: String,
    onQueryChange: (String) -> Unit,
    filter: ClipFilter,
    onFilterChange: (ClipFilter) -> Unit,
    selectedPeerId: String?,
    onPeerChange: (String?) -> Unit,
    loading: Boolean,
    loadFailed: Boolean,
    hasMore: Boolean,
    onLoadMore: () -> Unit,
    pendingRemovalCount: Int,
    pendingSecondsLeft: Int,
    nowMs: Long,
    actions: ClipActions,
    onUndoRemovals: () -> Unit,
    modifier: Modifier = Modifier,
    otpConfig: OtpConfig = OtpConfig(),
    otpConfigReady: Boolean = true,
    notificationCodeId: String? = null,
    onConsumeNotificationCode: () -> Unit = {},
    onSetUpCodes: () -> Unit = {},
    activeOtpCount: Int = 0,
    pinnedOnly: Boolean = false,
    onTogglePinned: () -> Unit = {},
    activeSpace: String? = null,
    onWorkspace: (WorkspacePage, String?) -> Unit = { _, _ -> },
    listState: LazyListState = rememberLazyListState(),
    dropState: ClipDropState = remember { ClipDropState() },
    edgeTimelineSide: EdgeTimelineSide = EdgeTimelineSide.RIGHT,
    onDrop: (DropTarget) -> Unit = {},
    onPairDevice: () -> Unit = {},
    onRequestDelete: (List<PasteItem>) -> Unit
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val largeText = LocalDensity.current.fontScale >= 1.5f
    var detailId by rememberSaveable { mutableStateOf<String?>(null) }
    var detailImage by rememberSaveable { mutableStateOf(0) }
    var receiptItemId by remember { mutableStateOf<String?>(null) }
    // PRO-86 Wave 2: in-app sharing reuses the compact bottom share sheet.
    val share = viewModel<InAppShare>()
    LaunchedEffect(share.finished) {
        share.finished?.let {
            share.selectionSucceeded?.let { success ->
                if (success) actions.confirmFeedback() else actions.rejectFeedback()
            }
            actions.message(it)
            share.messageShown()
        }
    }
    var expandedId by rememberSaveable { mutableStateOf<String?>(null) }
    val requestDelete by rememberUpdatedState(onRequestDelete)
    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    var openedCodeId by rememberSaveable { mutableStateOf<String?>(null) }
    var notifiedCode by remember { mutableStateOf<PasteItem?>(null) }
    LaunchedEffect(notificationCodeId) {
        if (notificationCodeId != null) {
            notifiedCode = null
            openedCodeId = notificationCodeId
            detailImage = 0
            detailId = notificationCodeId
            onConsumeNotificationCode()
        }
    }
    LaunchedEffect(openedCodeId, version, status?.deviceId, otpConfigReady) {
        val id = openedCodeId ?: return@LaunchedEffect
        if (status == null || !otpConfigReady) return@LaunchedEffect
        val resolved = withContext(Dispatchers.IO) {
            findNotifiedCode(UniSyncBridge.listActiveOtps(), id, System.currentTimeMillis())
        }
        if (openedCodeId != id || detailId != id) return@LaunchedEffect
        val expiredWhileOpen = notifiedCode?.codeExpired(System.currentTimeMillis()) == true
        notifiedCode = resolved
        if (resolved == null) {
            detailId = null
            openedCodeId = null
            if (!expiredWhileOpen) actions.message("This verification code has expired or is unavailable in this space.")
        }
    }
    LaunchedEffect(notifiedCode, nowMs) {
        val code = notifiedCode ?: return@LaunchedEffect
        if (code.id == openedCodeId && code.id == detailId && code.codeExpired(nowMs)) {
            detailId = null
            openedCodeId = null
            notifiedCode = null
        }
    }
    LaunchedEffect(detailId) {
        if (detailId != openedCodeId) {
            openedCodeId = null
            notifiedCode = null
        }
    }
    var captureHealth by remember { mutableStateOf(OtpHealthChecker.inspect(context)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { captureHealth = OtpHealthChecker.inspect(context) }
    var emailConfigured by remember { mutableStateOf(false) }
    LaunchedEffect(version, status?.deviceId) {
        emailConfigured = withContext(Dispatchers.IO) { MailCodes.hasConfiguredAccount(context) }
    }
    val codeEmpty = codeEmptyState(
        hasFilters = query.isNotBlank() || selectedPeerId != null || pinnedOnly,
        captureEnabled = otpConfig.enabled,
        captureSourceAvailable = captureHealth.notificationAccessGranted || captureHealth.smsFallbackActive || emailConfigured
    )
    var policy by remember { mutableStateOf<ClipboardDownloadPolicy?>(null) }
    LaunchedEffect(version, status?.deviceId) {
        policy = withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.clipboardDownloadPolicy().effective }.getOrNull()
        }
    }
    fun raiseLimitAction(item: PasteItem): (() -> Unit)? =
        if (policy?.canRaiseLimitFor(item.totalSizeBytes) == true) {
            { actions.raiseDownloadLimitForItem(item) }
        } else null

    val thisDeviceId = status?.deviceId?.takeIf { it.isNotEmpty() }
    val peers = status?.peers.orEmpty()
    var showSources by remember { mutableStateOf(false) }
    val sections = remember(items, nowMs / 60_000L) { buildSections(items, nowMs) }

    // PRO-86 Wave 2: selection moves bulk actions to the floating bottom action dock; dragging reveals Drop & Queue.
    val selectionActive = dropState.selectionArmed || dropState.selectionActive
    val selectableIds = remember(items) { items.filterNot { it.isOtp }.map { it.id } }
    val selectedClips = items.filter { it.id in dropState.selectedIds }

    LaunchedEffect(selectionActive) {
        if (selectionActive) expandedId = null
    }
    BackHandler(enabled = !selectionActive && expandedId != null) {
        expandedId = null
    }

    Box(modifier = modifier.fillMaxSize().imePadding()) {
        Column(Modifier.fillMaxSize()) {
            if (selectionActive) {
                val summaryText = SelectionDockLogic.selectionSummary(selectedClips.size, dropState.selectedIds.size)
                val showClear = SelectionDockLogic.showClearAction(
                    visibleSelected = selectedClips.size,
                    totalSelected = dropState.selectedIds.size,
                    selectableCount = selectableIds.size
                )
                SelectionHeaderRow(
                    summaryText = summaryText,
                    hasSelection = dropState.selectionActive,
                    showClear = showClear,
                    canSelectAll = selectableIds.isNotEmpty(),
                    largeText = largeText,
                    onSelectAll = { dropState.selectAll(selectableIds) },
                    onClearSelection = dropState::clearSelection,
                    onDone = dropState::clear
                )
            } else {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(start = UniSyncSpacing.screen, end = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    UniSyncSearchField(
                        value = query,
                        onValueChange = onQueryChange,
                        placeholder = "Search clips",
                        modifier = Modifier.weight(1f)
                    )
                    if (peers.isNotEmpty() || activeSpace != null) {
                        Box {
                            UniSyncIconButton(
                                UniSyncIcons.Phone,
                                selectedPeerId?.let { id -> peers.firstOrNull { it.deviceId == id }?.deviceName }
                                    ?.let { "Clip source: $it" } ?: "Clip sources and spaces",
                                { showSources = true },
                                tint = if (selectedPeerId != null) c.accent.fg else c.text.secondary
                            )
                            DropdownMenu(expanded = showSources, onDismissRequest = { showSources = false }) {
                                if (peers.isNotEmpty()) {
                                    DropdownMenuItem(
                                        text = { Text("All devices") },
                                        onClick = { onPeerChange(null); showSources = false },
                                        trailingIcon = if (selectedPeerId == null) {
                                            { Icon(UniSyncIcons.Check, "Selected") }
                                        } else null
                                    )
                                    peers.forEach { peer ->
                                        DropdownMenuItem(
                                            text = {
                                                Column {
                                                    Text(if (peer.isSelf) "This phone" else peer.deviceName)
                                                    if (!peer.isSelf) Text(
                                                        if (peer.connected) "Online" else "Offline",
                                                        style = MaterialTheme.typography.bodySmall,
                                                        color = c.text.secondary
                                                    )
                                                }
                                            },
                                            onClick = { onPeerChange(peer.deviceId); showSources = false },
                                            trailingIcon = if (peer.deviceId == selectedPeerId) {
                                                { Icon(UniSyncIcons.Check, "Selected") }
                                            } else null
                                        )
                                    }
                                }
                                if (activeSpace != null) DropdownMenuItem(text = { Text("Spaces · $activeSpace") }, onClick = {
                                    showSources = false
                                    onWorkspace(WorkspacePage.SPACES, null)
                                })
                            }
                        }
                    }
                    if (selectableIds.isNotEmpty()) {
                        TextButton(
                            onClick = { dropState.selectionArmed = true },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Select") }
                    }
                }
            }
            if (activeSpace != null) {
                TextButton(
                    onClick = { onWorkspace(WorkspacePage.SPACES, null) },
                    modifier = Modifier.padding(horizontal = 12.dp).heightIn(min = 48.dp)
                ) { Text("Space: $activeSpace") }
            }
            UniSyncFilterChips(
                options = ClipFilter.contentFilters,
                selected = filter,
                label = { option ->
                    if (option == ClipFilter.CODES && activeOtpCount > 0) "Codes ($activeOtpCount)" else option.label
                },
                onSelect = onFilterChange,
                pinned = pinnedOnly,
                onTogglePinned = onTogglePinned
            )
            if (pendingRemovalCount > 0) {
                RecentlyRemovedChip(pendingRemovalCount, pendingSecondsLeft) {
                    actions.confirmFeedback()
                    onUndoRemovals()
                }
            }
            if (sections.isEmpty() && !hasMore && !loading && !loadFailed) {
                EmptyFeed(
                    searching = query.isNotBlank() || filter != ClipFilter.ALL || selectedPeerId != null || pinnedOnly,
                    filter = filter,
                    codeEmpty = codeEmpty,
                    onSetUpCodes = onSetUpCodes,
                    onClearCodeFilters = {
                        onQueryChange("")
                        onPeerChange(null)
                        if (pinnedOnly) onTogglePinned()
                    },
                    onClearFilters = {
                        onQueryChange("")
                        onFilterChange(ClipFilter.ALL)
                        onPeerChange(null)
                        if (pinnedOnly) onTogglePinned()
                    },
                    // Offered only when the engine has answered, so "none" is known and not assumed.
                    onPairDevice = onPairDevice.takeIf { status != null && peers.none { !it.isSelf } },
                    onSyncClipboard = actions::captureNow,
                    onAddTile = { requestAddTile(context, actions) }
                )
            } else {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(
                        start = UniSyncSpacing.screen,
                        end = UniSyncSpacing.screen,
                        top = 8.dp,
                        bottom = LocalDockInset.current + 16.dp
                    ),
                    verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap)
                ) {
                    if (loadFailed && sections.isNotEmpty()) {
                        item(key = "clipboard-refresh-failed") {
                            TextButton(
                                onClick = onLoadMore,
                                enabled = !loading,
                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                            ) { Text("Couldn’t refresh · Retry") }
                        }
                    }
                    sections.forEachIndexed { index, section ->
                        // At the top, keep a restored Pinned or newly created Today section in view.
                        val key = if (index == 0) "feed-start" else "header-${section.title}"
                        item(key = key) { SectionLabel(section.title) }
                        items(section.items, key = { it.id }) { item ->
                            // The swipe state keeps its first callback, so read the clip as it is now.
                            val latest by rememberUpdatedState(item)
                            val dismissState = rememberSwipeToDismissBoxState(
                                confirmValueChange = { value ->
                                    if (latest.isOtp) return@rememberSwipeToDismissBoxState false
                                    when (value) {
                                        SwipeToDismissBoxValue.StartToEnd -> actions.togglePin(latest)
                                        SwipeToDismissBoxValue.EndToStart -> requestDelete(listOf(latest))
                                        SwipeToDismissBoxValue.Settled -> Unit
                                    }
                                    // The card always returns; the list removes it when the clip goes.
                                    false
                                }
                            )
                            val selectable = selectionActive && !item.isOtp
                            val otpBlockedInSelection = selectionActive && item.isOtp
                            val selected = item.id in dropState.selectedIds
                            val rowModifier = when {
                                selectable -> Modifier
                                    .clearAndSetSemantics { }
                                    .focusProperties { canFocus = false }
                                otpBlockedInSelection -> Modifier
                                    .alpha(0.55f)
                                    .clearAndSetSemantics {
                                        contentDescription = "Verification code, not included in bulk selection"
                                    }
                                    .focusProperties { canFocus = false }
                                else -> Modifier
                            }
                            Box {
                            SwipeToDismissBox(
                                state = dismissState,
                                // While selecting, TalkBack and focus target only the selection row, not card buttons.
                                modifier = rowModifier,
                                gesturesEnabled = !selectionActive && !item.isOtp,
                                backgroundContent = {
                                    val direction = dismissState.dismissDirection
                                    val isPinSwipe = direction == SwipeToDismissBoxValue.StartToEnd
                                    val bg = when (direction) {
                                        SwipeToDismissBoxValue.StartToEnd -> c.accent.subtle
                                        SwipeToDismissBoxValue.EndToStart -> c.status.danger.solid
                                        SwipeToDismissBoxValue.Settled -> c.surface.canvas
                                    }
                                    val fg = when (direction) {
                                        SwipeToDismissBoxValue.StartToEnd -> c.accent.fg
                                        SwipeToDismissBoxValue.EndToStart -> c.status.danger.onSolid
                                        SwipeToDismissBoxValue.Settled -> c.text.secondary
                                    }
                                    Box(
                                        modifier = Modifier
                                            .fillMaxSize()
                                            .clip(RoundedCornerShape(12.dp))
                                            .background(bg)
                                            .padding(horizontal = 20.dp),
                                        contentAlignment = if (isPinSwipe) Alignment.CenterStart else Alignment.CenterEnd
                                    ) {
                                        if (direction != SwipeToDismissBoxValue.Settled) {
                                            Row(
                                                verticalAlignment = Alignment.CenterVertically,
                                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                                            ) {
                                                Icon(
                                                    imageVector = if (isPinSwipe) UniSyncIcons.Pin else UniSyncIcons.Delete,
                                                    contentDescription = null,
                                                    tint = fg,
                                                    modifier = Modifier.size(20.dp)
                                                )
                                                Text(
                                                    text = if (isPinSwipe) {
                                                        if (item.isPinned) "Unpin" else "Pin"
                                                    } else {
                                                        "Delete"
                                                    },
                                                    style = MaterialTheme.typography.labelLarge,
                                                    color = fg
                                                )
                                            }
                                        }
                                    }
                                }
                            ) {
                                val receiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
                                val isExpanded = !selectionActive && expandedId == item.id
                                if (item.isOtp) {
                                    OtpClipCard(
                                        item = item,
                                        thisDeviceId = thisDeviceId,
                                        nowMs = nowMs,
                                        maskByDefault = otpConfig.maskByDefault,
                                        onCopyOtp = { actions.copyOtp(item, burnAfterPaste = false) },
                                        onCopyAndBurnOtp = { actions.copyOtp(item, burnAfterPaste = true) },
                                        onOpenDetail = { detailId = item.id },
                                        receiptState = receiptState,
                                        onOpenReceipts = { receiptItemId = item.id },
                                        expanded = isExpanded,
                                        onToggleExpand = {
                                            expandedId = if (isExpanded) null else item.id
                                        }
                                    )
                                } else {
                                    ClipCard(
                                        item = item,
                                        thisDeviceId = thisDeviceId,
                                        nowMs = nowMs,
                                        onCopy = { actions.copy(item) },
                                        onCopyPlain = { actions.copyAsPlainText(item) },
                                        onTogglePin = { actions.togglePin(item) },
                                        onShare = { share.open(listOf(item)) },
                                        onDelete = { requestDelete(listOf(item)) },
                                        onOpenDetail = { detailImage = 0; detailId = item.id },
                                        onOpenImage = { position -> detailImage = position; detailId = item.id },
                                        onActivateEntity = { entity -> actions.activateEntity(entity, sourceItem = item) },
                                        receiptState = receiptState,
                                        onOpenReceipts = { receiptItemId = item.id },
                                        expanded = isExpanded,
                                        onToggleExpand = {
                                            expandedId = if (isExpanded) null else item.id
                                        },
                                        attachmentRequest = actions.attachmentRequest(item),
                                        onRequestAttachment = { req -> actions.requestAttachment(item, req) },
                                        onRaiseDownloadLimit = raiseLimitAction(item),
                                        onCopyValue = { actions.copyValue(it, sourceItem = item) },
                                        onCopyCleanUrl = { actions.copyCleanUrl(item) },
                                        onOpenLink = { clean -> actions.openClipUrl(item, clean) },
                                        onCopyFencedCode = { actions.copyFencedCode(item) },
                                        selectionMode = selectable,
                                        selected = selected
                                    )
                                }
                            }
                            if (selectable) {
                                // Unified selection hit target: no card controls intercept taps or focus while selecting.
                                Box(
                                    modifier = Modifier
                                        .matchParentSize()
                                        .clip(RoundedCornerShape(12.dp))
                                        .toggleable(
                                            value = selected,
                                            role = Role.Checkbox,
                                            onValueChange = { dropState.toggle(item.id) }
                                        )
                                        .semantics { contentDescription = item.spokenSummary() }
                                )
                                if (selected) {
                                    ClipDragHandle(
                                        dropState, onDrop,
                                        Modifier.align(Alignment.TopEnd).padding(top = 4.dp, end = 4.dp)
                                    )
                                }
                            } else if (otpBlockedInSelection) {
                                // Absorb stray taps on verification codes during bulk selection without blocking list scroll.
                                Box(
                                    modifier = Modifier
                                        .matchParentSize()
                                        .pointerInput(item.id) { detectTapGestures { } }
                                )
                            }
                            }
                        }
                    }
                    if (hasMore || (loadFailed || loading) && sections.isEmpty()) {
                        item(key = "clipboard-page") {
                            // Reaching the end loads the next page. The button stays for a retry.
                            LaunchedEffect(hasMore, loading, loadFailed) {
                                if (hasMore && !loading && !loadFailed) onLoadMore()
                            }
                            TextButton(
                                onClick = onLoadMore,
                                enabled = !loading,
                                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                            ) {
                                Text(when {
                                    loading -> "Loading clips…"
                                    loadFailed -> "Couldn’t load clips. Retry"
                                    else -> "Load more clips"
                                })
                            }
                        }
                    }
                }
            }
        }

        // Scroll-only Edge Timeline: appears while scrolling/scrubbing, fades ~1 s after.
        EdgeTimeline(
            listState = listState,
            side = edgeTimelineSide,
            modifier = Modifier.padding(bottom = LocalDockInset.current)
        )
    }

    val detailItem = detailId?.let { id ->
        if (id == openedCodeId) notifiedCode?.takeIf { it.id == id && !it.codeExpired(nowMs) }
        else items.firstOrNull { it.id == id }
    }
    if (detailItem != null) {
        val detailReceiptState = computeDeliveryReceiptState(detailItem, peers, thisDeviceId)
        ClipDetailSheet(
            item = detailItem,
            initialImage = detailImage,
            deleteCodeAfterCopy = otpConfig.burnAfterPaste,
            thisDeviceId = thisDeviceId,
            workspaceActions = {
                SyncClipMenu(detailItem, peers, actions)
                ClipActionRow("Send to Team", UniSyncIcons.Teams) {
                    detailId = null
                    onWorkspace(WorkspacePage.DISPATCH, detailItem.id)
                }
                SettingsDivider()
                ClipActionRow("Copied Stack", UniSyncIcons.Stack) {
                    detailId = null
                    onWorkspace(WorkspacePage.STACK, detailItem.id)
                }
                SettingsDivider()
            },
            onDismiss = { detailId = null },
            onCopy = {
                if (detailItem.isOtp) {
                    actions.copyOtp(detailItem, burnAfterPaste = otpConfig.burnAfterPaste)
                } else {
                    actions.copy(detailItem)
                }
                detailId = null
            },
            onCopyPlain = {
                actions.copyAsPlainText(detailItem)
                detailId = null
            },
            onShare = {
                detailId = null
                share.open(listOf(detailItem))
            },
            onOpen = { actions.open(detailItem) },
            onSave = { actions.save(detailItem) },
            onTogglePin = { actions.togglePin(detailItem) },
            onDelete = {
                detailId = null
                requestDelete(listOf(detailItem))
            },
            onSaveEdit = { text -> actions.editClip(detailItem, text) },
            onUpdateTags = { actions.updateTags(detailItem, it) },
            onViewImage = { show -> actions.whenVisible(detailItem, show) },
            attachmentRequest = actions.attachmentRequest(detailItem),
            onRequestAttachment = { actions.requestAttachment(detailItem, it) },
            onCopyValue = { actions.copyValue(it, sourceItem = detailItem) },
            onActivateEntity = { entity -> actions.activateEntity(entity, sourceItem = detailItem) },
            onBurnOtp = if (detailItem.codeCanBeBurned) {
                {
                    detailId = null
                    actions.burnOtp(detailItem)
                }
            } else null,
            onDismissOtp = if (detailItem.isOtp) {
                {
                    detailId = null
                    actions.dismissOtp(detailItem)
                }
            } else null,
            onMuteOtpSender = if (detailItem.otpSender != null) {
                {
                    detailId = null
                    actions.muteOtpSender(detailItem)
                }
            } else null,
            maskCodes = otpConfig.maskByDefault,
            receiptState = detailReceiptState,
            onOpenReceipts = {
                detailId = null
                receiptItemId = detailItem.id
            },
            onCopyCleanUrl = { actions.copyCleanUrl(detailItem) },
            onRaiseDownloadLimit = raiseLimitAction(detailItem)
        )
    }

    val receiptItem = receiptItemId?.let { id -> items.firstOrNull { it.id == id } }
    if (receiptItem != null) {
        val sheetReceiptState = computeDeliveryReceiptState(receiptItem, peers, thisDeviceId)
        val breakdown = remember(receiptItem, peers, thisDeviceId) {
            buildPeerDeliveryBreakdown(receiptItem, peers, thisDeviceId)
        }
        DeliveryReceiptSheet(
            state = sheetReceiptState,
            entries = breakdown,
            onDismiss = { receiptItemId = null },
            onDownload = if (receiptItem.isAttachment && !receiptItem.blobCached) {
                { actions.requestAttachment(receiptItem, AttachmentRequest.DOWNLOAD) }
            } else null,
            onKeepOffline = if (receiptItem.isAttachment && !receiptItem.keptOffline) {
                { actions.requestAttachment(receiptItem, AttachmentRequest.KEEP_OFFLINE) }
            } else null
        )
    }

    share.batch?.let { batch ->
        val shared = batch.records.map { it.item }
        val item = shared.first()
        val several = "${shared.size} clips".takeIf { shared.size > 1 }
        val maskedCode = item.otpInfo?.takeIf { otpConfig.maskByDefault }?.let { maskOtpCode(it.code) }
        ShareBottomSheet(
            title = several ?: maskedCode
                ?: item.previewText.lineSequence().firstOrNull()?.take(80)?.takeIf { it.isNotBlank() }
                ?: item.fileName?.takeIf { it.isNotBlank() } ?: "Clip",
            preview = if (several != null) "" else maskedCode ?: item.previewText,
            batch = batch,
            peers = peers,
            repository = share.repository,
            onDone = {},
            onDismiss = share::close,
            retained = share.draft,
            onPairDevice = { onPairDevice?.invoke() }
        )
    }
}

@Composable
internal fun RecentlyRemovedChip(count: Int, secondsLeft: Int, onUndo: () -> Unit) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .padding(horizontal = UniSyncSpacing.screen, vertical = 4.dp)
            .minimumInteractiveComponentSize()
            .heightIn(min = 48.dp)
            .clip(CircleShape)
            .background(c.accent.subtle)
            .border(1.dp, c.accent.border, CircleShape)
            .clickable(role = Role.Button, onClick = onUndo)
            .semantics {
                liveRegion = LiveRegionMode.Polite
                contentDescription = if (count == 1) "One clip removed. Undo" else "$count clips removed. Undo"
            }
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Icon(UniSyncIcons.Syncing, null, tint = c.accent.fg, modifier = Modifier.size(16.dp))
        Text(
            text = "Removed $count · ${secondsLeft / 60}:${(secondsLeft % 60).toString().padStart(2, '0')}",
            modifier = Modifier.weight(1f, fill = false).clearAndSetSemantics {},
            style = UniSyncCaption,
            color = c.accent.fg
        )
        Text(
            "Undo",
            modifier = Modifier.clearAndSetSemantics {},
            style = MaterialTheme.typography.labelLarge,
            color = c.accent.fg
        )
    }
}

@Composable
private fun SelectionHeaderRow(
    summaryText: String,
    hasSelection: Boolean,
    showClear: Boolean,
    canSelectAll: Boolean,
    largeText: Boolean,
    onSelectAll: () -> Unit,
    onClearSelection: () -> Unit,
    onDone: () -> Unit
) {
    val c = UniSyncTheme.colors
    if (largeText) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = UniSyncSpacing.screen, end = 8.dp, bottom = 6.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp)
        ) {
            Text(
                text = summaryText,
                modifier = Modifier.fillMaxWidth().announced(),
                style = MaterialTheme.typography.titleSmall,
                color = if (hasSelection) c.text.primary else c.text.secondary,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (showClear) {
                    TextButton(onClick = onClearSelection, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text("Clear")
                    }
                } else if (canSelectAll) {
                    TextButton(onClick = onSelectAll, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text("Select all")
                    }
                }
                TextButton(onClick = onDone, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Done", color = c.accent.fg)
                }
            }
        }
    } else {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .padding(start = UniSyncSpacing.screen, end = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text(
                text = summaryText,
                modifier = Modifier.weight(1f).announced(),
                style = MaterialTheme.typography.titleSmall,
                color = if (hasSelection) c.text.primary else c.text.secondary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
            if (showClear) {
                TextButton(onClick = onClearSelection, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Clear")
                }
            } else if (canSelectAll) {
                TextButton(onClick = onSelectAll, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Select all")
                }
            }
            TextButton(onClick = onDone, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Done", color = c.accent.fg)
            }
        }
    }
}

internal enum class CodeEmptyState(val title: String, val detail: String) {
    FILTERED("No codes match these filters", "Clear search and source filters to see all active codes in this space."),
    SETUP("Verification code capture needs setup", "Check which sources UniSync can read on this phone."),
    EMPTY("No active verification codes", "Codes appear here when captured or received and expire after a few minutes.")
}

internal fun codeEmptyState(hasFilters: Boolean, captureEnabled: Boolean, captureSourceAvailable: Boolean) = when {
    hasFilters -> CodeEmptyState.FILTERED
    !captureEnabled || !captureSourceAvailable -> CodeEmptyState.SETUP
    else -> CodeEmptyState.EMPTY
}

internal fun findNotifiedCode(items: List<PasteItem>, id: String, nowMs: Long): PasteItem? =
    items.firstOrNull { it.id == id && it.isOtp && !it.codeExpired(nowMs) }

@Composable
private fun EmptyFeed(
    searching: Boolean,
    filter: ClipFilter,
    codeEmpty: CodeEmptyState,
    onSetUpCodes: () -> Unit,
    onClearCodeFilters: () -> Unit,
    onClearFilters: () -> Unit,
    onPairDevice: (() -> Unit)?,
    onSyncClipboard: () -> Unit,
    onAddTile: () -> Unit
) {
    val c = UniSyncTheme.colors
    val isCodes = filter == ClipFilter.CODES
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = 32.dp, end = 32.dp, top = 24.dp, bottom = LocalDockInset.current + 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center
    ) {
        Icon(
            imageVector = if (isCodes) UniSyncIcons.OtpKey else UniSyncIcons.Clipboard,
            contentDescription = null,
            tint = c.text.tertiary,
            modifier = Modifier.size(48.dp)
        )
        Spacer(Modifier.height(12.dp))
        Text(
            text = when {
                isCodes -> codeEmpty.title
                searching -> "No matching clips"
                else -> "Nothing here yet"
            },
            style = MaterialTheme.typography.titleSmall,
            color = c.text.primary
        )
        Spacer(Modifier.height(4.dp))
        Text(
            text = when {
                isCodes -> codeEmpty.detail
                searching -> "Clear the filters to show all clips."
                // Android 10 and later only let UniSync read a copy when the user asks for it.
                Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q ->
                    "Copy something, then tap Sync clipboard above or use the Quick Settings tile."
                else -> "Copy something and it will appear here, encrypted."
            },
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary,
            textAlign = TextAlign.Center
        )
        if (isCodes) {
            when (codeEmpty) {
                CodeEmptyState.FILTERED -> TextButton(onClick = onClearCodeFilters, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Clear filters")
                }
                CodeEmptyState.SETUP -> TextButton(onClick = onSetUpCodes, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Set up verification codes")
                }
                CodeEmptyState.EMPTY -> Unit
            }
        } else if (searching) {
            TextButton(onClick = onClearFilters, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Clear filters")
            }
        } else {
            Spacer(Modifier.height(16.dp))
            if (!isCodes) {
                TextButton(onClick = onSyncClipboard, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Sync clipboard", color = c.accent.fg)
                }
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && !isCodes) {
                TextButton(onClick = onAddTile, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Add tile", color = c.accent.fg)
                }
            }
            if (onPairDevice != null) {
                TextButton(onClick = onPairDevice, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Pair a device", color = c.accent.fg)
                }
            }
        }
    }
}

@Composable
private fun ClipDragHandle(dropState: ClipDropState, onDrop: (DropTarget) -> Unit, modifier: Modifier) {
    val c = UniSyncTheme.colors
    val currentDrop by rememberUpdatedState(onDrop)
    var origin by remember { mutableStateOf(Offset.Zero) }
    Box(
        modifier = modifier
            .size(48.dp)
            .onGloballyPositioned { origin = it.positionInRoot() }
            .pointerInput(dropState) {
                // Several handles can be mounted. Only the source owns cancellation.
                var active = false
                fun finish(deliver: Boolean) {
                    if (!active) return
                    try {
                        if (deliver) dropState.hovered?.let(currentDrop)
                    } finally {
                        active = false
                        dropState.endDrag()
                    }
                }
                try {
                    detectDragGestures(
                        onDragStart = { active = dropState.beginDrag(origin + it) },
                        onDragEnd = { finish(true) },
                        onDragCancel = { finish(false) }
                    ) { change, _ ->
                        if (active) {
                            change.consume()
                            dropState.moveDrag(origin + change.position)
                        }
                    }
                } finally {
                    finish(false)
                }
            }
            .padding(6.dp)
            .clip(CircleShape)
            .background(c.accent.solid),
        contentAlignment = Alignment.Center
    ) {
        Icon(UniSyncIcons.DragHandle, "Drag selection", Modifier.size(18.dp), tint = c.accent.onSolid)
    }
}
