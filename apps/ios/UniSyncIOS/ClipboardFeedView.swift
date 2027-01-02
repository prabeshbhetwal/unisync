import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit)
import UIKit
#endif

enum ClipboardViewMode: String, CaseIterable, Identifiable, Sendable {
    case inlineStream = "stream"
    case masonry = "masonry"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .inlineStream: "Stream"
        case .masonry: "Masonry"
        }
    }

    var symbol: String {
        switch self {
        case .inlineStream: "list.bullet.below.rectangle"
        case .masonry: "square.grid.2x2"
        }
    }
}

struct ClipboardFeedView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.openURL) private var openURL

    @AppStorage("clipboard.viewMode") private var viewModeRaw = ClipboardViewMode.inlineStream.rawValue
    @State private var width: CGFloat = 0
    @State private var expandedItemID: UUID?
    @State private var detail: ClipDraft?
    /// The clip to open once the person agrees to drop the edits in the open one.
    @State private var nextDetail: PasteItem?
    @State private var shareItem: PasteItem?
    @State private var selecting = false
    @State private var workspaceSelection: WorkspaceSelection?
    @AppStorage("workspace.contentHidden") private var contentHidden = false
    @AppStorage(TimelineSide.key) private var side = TimelineSide.right
    @State private var timeline = EdgeTimelineState()
    @State private var timelineVisible = false
    @Environment(\.dockTabIsActive) private var active
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @State private var scrubDate: Date?
    @State private var scrubIndex = 0
    @State private var railFrame = CGRect.zero
    @GestureState private var drag: ClipDrag?
    @GestureState private var scrubbing = false
    @State private var targets: [ClipDrag.Target: CGRect] = [:]
    @State private var confirmation: DeviceDrop?
    @State private var sending = false
    @State private var canCancelSend = false
    @State private var sendProgressText = "Preparing…"
    @State private var sendTask: Task<Void, Never>?

    private struct DeviceDrop {
        enum Mode {
            case sendOriginals
            case syncHistory
        }
        let peer: CirclePeer
        let ids: [UUID]
        let mode: Mode
    }

    @State private var importing = false
    @State private var pinnedDeletion: PasteItem?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var viewMode: ClipboardViewMode {
        get { ClipboardViewMode(rawValue: viewModeRaw) ?? .inlineStream }
        nonmutating set { viewModeRaw = newValue.rawValue }
    }

    private var selectedHasOfflineCandidate: Bool {
        store.selected.contains { id in
            guard let item = store.items.first(where: { $0.id == id }) else { return false }
            return (item.type == .file || item.type == .image) && !item.keptOffline
        }
    }

    private var selectedHasAttachment: Bool {
        store.selected.contains { id in
            guard let item = store.items.first(where: { $0.id == id }) else { return false }
            return item.type == .file || item.type == .image
        }
    }

    private var masonryColumns: [GridItem] {
        // Half the width breaks words in the middle at these sizes.
        if dynamicTypeSize.isAccessibilitySize { return [GridItem(.flexible(), alignment: .top)] }
        if horizontalSizeClass == .regular {
            return [GridItem(.adaptive(minimum: 196, maximum: 260), spacing: 10, alignment: .top)]
        }
        return [
            GridItem(.flexible(), spacing: 10, alignment: .top),
            GridItem(.flexible(), spacing: 10, alignment: .top),
        ]
    }

    private var timelineEnabled: Bool { active && !selecting && drag == nil && store.filtered.count > 1 }

    /// Room for the list and the open clip side by side. Split View and Slide Over fall back to the sheet.
    /// Accessibility text sizes need the full width, or the list breaks words in half.
    private var showsDetailPane: Bool { horizontalSizeClass == .regular && width >= Self.paneMinimumWidth && !dynamicTypeSize.isAccessibilitySize }

    private static let paneMinimumWidth: CGFloat = {
        #if DEBUG && targetEnvironment(simulator)
        // UI tests cannot resize the window, so they raise this and turn the iPad instead.
        if let width = ProcessInfo.processInfo.environment["UNISYNC_UI_TEST_PANE_WIDTH"].flatMap(Double.init) { return width }
        #endif
        return 760
    }()

    /// Every way to open a clip comes through here, so edits in the open one are never dropped without asking.
    private func open(_ item: PasteItem) {
        guard let detail else {
            self.detail = ClipDraft(item)
            return
        }
        guard detail.id != item.id else { return }
        let stored = store.items.first { $0.id == detail.id } ?? detail.item
        if detail.hasUnsavedChanges(from: stored, nativeMode: store.nativeMode) { nextDetail = item } else { self.detail = ClipDraft(item) }
    }

    var body: some View {
        HStack(spacing: 0) {
            feed.frame(maxWidth: showsDetailPane ? min(460, width * 0.45) : .infinity)
            if showsDetailPane {
                Divider().ignoresSafeArea()
                detailPane.frame(maxWidth: .infinity)
                    .confirmsDiscard(isPresented: Binding(get: { nextDetail != nil }, set: { if !$0 { nextDetail = nil } })) {
                        if let nextDetail { detail = ClipDraft(nextDetail) }
                    }
            }
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        .onChange(of: showsDetailPane) { nextDetail = nil }
        .deletesPinnedClip($pinnedDeletion)
    }

    @ViewBuilder private var detailPane: some View {
        if let detail {
            PasteDetailSheet(draft: detail, onClose: { self.detail = nil }).id(detail.id)
        } else {
            NavigationStack {
                ContentUnavailableView("No clip open", systemImage: "doc.text", description: Text("Choose a clip to see it here.").foregroundStyle(.secondaryText))
                    .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            }
        }
    }

    private var feed: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                Group {
                    switch viewMode {
                    case .inlineStream: inlineStreamContent
                    case .masonry: masonryContent
                    }
                }
                .modifier(ScrollActivity { moving in
                    guard timelineEnabled else { return }
                    timeline.scrolling = moving
                    recordMotion()
                })
                .scrollDisabled(drag != nil || scrubbing)
                .overlay(alignment: side == .right ? .trailing : .leading) {
                    if timelineEnabled, timelineVisible || voiceOver {
                        timelineRail(proxy)
                    }
                }
                // Observe drags from the 44pt rail without putting a hit-test shield over row taps.
                .simultaneousGesture(timelineDrag(proxy), including: timelineEnabled && timelineVisible ? .all : .subviews)
                .task(id: timeline.lastMotion) {
                    guard let motion = timeline.lastMotion else { return }
                    do { try await Task.sleep(until: motion + .seconds(1), clock: .continuous) } catch { return }
                    guard timeline.lastMotion == motion else { return }
                    timelineVisible = timeline.visible(at: .now)
                    if !scrubbing { scrubDate = nil }
                }
                .overlay(alignment: .bottom) {
                    if let drag { dropTargets(drag) }
                    else if sending { deviceSendProgressBar }
                }
                .overlay {
                    if let drag { dragPreview(drag) }
                }
                .onChange(of: scrubbing) { _, moving in
                    timeline.scrubbing = moving && timelineEnabled
                    if !moving {
                        scrubDate = nil
                        if timelineEnabled { recordMotion() }
                    }
                }
                .onChange(of: timelineEnabled) { _, enabled in
                    if !enabled { resetTimeline() }
                }
                .onDisappear {
                    resetTimeline()
                    // Once offers/syncs have started (canCancelSend == false), do not cancel
                    // mid-flight companion text delivery when switching away from the feed.
                    if canCancelSend {
                        sendTask?.cancel()
                    }
                }
                .onPreferenceChange(DropFrames.self) { targets = $0 }
                .confirmationDialog(
                    confirmation?.mode == .syncHistory ? "Sync clipboard history?" : "Send these clips?",
                    isPresented: Binding(
                        get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }
                    ),
                    titleVisibility: .visible,
                    presenting: confirmation
                ) { drop in
                    switch drop.mode {
                    case .sendOriginals:
                        Button("Send \(drop.ids.count) to \(drop.peer.name)") { sendToDevice(drop) }
                    case .syncHistory:
                        Button("Sync \(drop.ids.count) to \(drop.peer.name)") { syncHistory(drop) }
                    }
                    Button("Cancel", role: .cancel) {}
                } message: { drop in
                    let clips = drop.ids.compactMap { id in store.items.first { $0.id == id } }
                    let hasAttachments = clips.contains { $0.type == .file || $0.type == .image }
                    let hasNonAttachments = clips.contains { $0.type != .file && $0.type != .image }
                    switch drop.mode {
                    case .sendOriginals:
                        if hasAttachments && hasNonAttachments {
                            Text("Images and files send as full originals via Transfers. Text clips stay as text.")
                        } else if hasAttachments {
                            Text("Images and files send as full originals via Transfers.")
                        }
                    case .syncHistory:
                        if hasAttachments {
                            Text("Syncs clipboard history and previews only. Drag to a device or use Share to send full originals.")
                        }
                    }
                }
            }
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .safeAreaInset(edge: .top, spacing: 0) {
                ClipboardFilterBar()
            }
            .navigationTitle(store.workspaceSummary?.spaceTitle ?? "Clips")
            .navigationBarTitleDisplayMode(.inline)
            .sheet(item: $workspaceSelection) { selection in
                NavigationStack {
                    selection.destination.toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button(selection.stack ? "Done" : "Close") { workspaceSelection = nil }
                        }
                    }
                }
                .tint(appearance.accent.fg(for: effectiveScheme))
                .presentationDetents([.medium, .large])
            }
            .searchable(text: $store.query, placement: .navigationBarDrawer(displayMode: .always),
                        prompt: store.filter == .all ? "Search clips" : "Search \(store.filter.title.lowercased())")
            .onChange(of: "\(store.filter)\(store.pinnedOnly)") { _, _ in
                store.selected = []
                selecting = false
                expandedItemID = nil
            }
            .toolbar {
                if let summary = store.workspaceSummary, summary.canSwitchSpace {
                    ToolbarItem(placement: .principal) { SpaceSwitcher(summary: summary) }
                }
                // “Both spaces” does not fit beside the words at the largest sizes. Holding the icon still shows them.
                e2eeToolbarItem(placement: .topBarLeading, status: store.circle,
                                iconOnly: dynamicTypeSize.isAccessibilitySize && store.workspaceSummary?.spaceTitle != nil)
                ToolbarItemGroup(placement: .topBarTrailing) {
                    if selecting {
                        Menu {
                            workspaceActions(store.selected)
                            Menu("Sync to device", systemImage: "laptopcomputer.and.iphone") {
                                if selectedHasAttachment {
                                    Section("Syncs clipboard history and previews only. Drag or Share to send full originals.") {
                                        ForEach(store.circle.peers) { peer in
                                            Button(peer.name) {
                                                confirmation = DeviceDrop(peer: peer, ids: store.selected, mode: .syncHistory)
                                            }
                                        }
                                    }
                                } else {
                                    ForEach(store.circle.peers) { peer in
                                        Button(peer.name) {
                                            confirmation = DeviceDrop(peer: peer, ids: store.selected, mode: .syncHistory)
                                        }
                                    }
                                }
                            }
                            .disabled(sending || store.circle.peers.isEmpty)
                        } label: {
                            Label("Workspace", systemImage: "ellipsis.circle")
                        }
                        .disabled(store.selected.isEmpty)
                        if selectedHasOfflineCandidate {
                            Button("Keep offline") {
                                store.keepSelectedOffline()
                                selecting = false
                            }
                        }
                        Button("Copy \(store.selected.count)") { store.copySelected(); selecting = false }
                            .disabled(store.selected.isEmpty)
                        Button("Done") { store.selected = []; selecting = false }
                    } else {
                        if scenePhase == .active {
                            // The system control checks pasteboard availability during initialization.
                            // Background snapshots must not make that query while iOS is suspending us.
                            PasteButton(supportedContentTypes: [.item]) { store.captureFromPasteboard($0) }
                                .disabled((store.nativeMode && !store.nativeReady) || store.capturing)
                                .labelStyle(.iconOnly)
                                .buttonBorderShape(.capsule)
                                .tint(appearance.accent.whiteTextFill(for: effectiveScheme))
                                .accessibilityIdentifier("clipboard.paste")
                        }
                        Menu {
                            if let deletion = store.pendingDeletes.last, store.visibleDeleteToast == nil {
                                Button("Undo delete", systemImage: "arrow.uturn.backward") { store.undo(deletion) }
                            }
                            Button(
                                viewMode == .inlineStream ? "Show as grid" : "Show as list",
                                systemImage: viewMode == .inlineStream ? "square.grid.2x2" : "list.bullet.below.rectangle"
                            ) {
                                withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                                    viewModeRaw = (viewMode == .inlineStream ? ClipboardViewMode.masonry : .inlineStream).rawValue
                                }
                            }
                            Divider()
                            Button("Import files", systemImage: "folder") { importing = true }
                            Button("Hide content", systemImage: "eye.slash") { contentHidden = true }
                                .keyboardShortcut("h", modifiers: [.command, .shift])
                            Button("Select items", systemImage: "checkmark.circle") {
                                expandedItemID = nil
                                selecting = true
                            }
                            .disabled(store.filtered.isEmpty)
                        } label: {
                            Label("Clipboard actions", systemImage: "ellipsis.circle")
                                .frame(minWidth: 44, minHeight: 44)
                        }
                        .accessibilityIdentifier("clipboard.actions")
                    }
                }
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: [.data], allowsMultipleSelection: true) { result in
                switch result {
                case .success(let urls): store.importFiles(urls)
                case .failure(let error):
                    if (error as NSError).code != NSUserCancelledError {
                        store.message = "Couldn’t open that file. Choose it again."
                    }
                }
            }
            .sheet(item: $shareItem) { item in
                NavigationStack { ShareSheetView(ids: [item.id]) }
                    .modifier(SpaceChangeCover(itemID: item.id, close: { shareItem = nil }))
                    .tint(appearance.accent.fg(for: effectiveScheme))
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
            }
            .onChange(of: store.items.map(\.id)) { _, ids in
                // Leaving the loaded pages is not the same as being deleted, so ask before closing a sheet.
                let open = [detail?.id, shareItem?.id].compactMap { $0 }.filter { !ids.contains($0) }
                guard !open.isEmpty else { return }
                Task {
                    for id in open where await store.isRemoved(id) {
                        if detail?.id == id { detail = nil }
                        if shareItem?.id == id { shareItem = nil }
                    }
                }
            }
            .sheet(item: Binding(get: { showsDetailPane ? nil : detail }, set: { if !showsDetailPane { detail = $0 } })) { draft in
                PasteDetailSheet(draft: draft)
                    .presentationDetents(draft.item.type == .file || draft.item.type == .image ? [.large] : [.medium, .large])
                    .presentationDragIndicator(.visible)
            }
        }
    }

    // MARK: - Inline Stream Surface

    private var inlineStreamContent: some View {
        List {
            if !store.clipboardQueueEntries.isEmpty {
                TitledSection("Queued from share") {
                    ForEach(store.clipboardQueueEntries) { entry in
                        SharedQueueEntryRow(entry: entry)
                            .listRowBackground(cardRowBackground)
                    }
                }
            }
            Section {
                if store.filtered.isEmpty && !store.loadingHistory && !store.historyError && !store.refreshFailed {
                    emptyStateView
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                }
                ForEach(store.filtered) { item in
                    if item.isOtp && !selecting {
                        OtpSmartCard(
                            item: item,
                            masked: store.isOtpMasked(item),
                            receiptState: store.deliveryReceiptState(for: item),
                            receiptEntries: store.peerReceiptBreakdown(for: item),
                            onToggleMask: { store.toggleRevealOtp(item) },
                            onCopy: { store.copyOtp(item) },
                            onBurn: { store.burnOtp(item) },
                            onAutoFillAndBurn: { store.copyAndBurnOtp(item) },
                            onDismissNotOtp: { store.dismissOtp(item, suppressSender: $0) },
                            onInspectReceipt: { store.refreshDeliveryStatus(for: item.id) },
                            onOpenDetails: { open(item) }
                        )
                        .listRowInsets(EdgeInsets(top: 5, leading: 16, bottom: 5, trailing: 16))
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                        .swipeActions {
                            Button("Delete", systemImage: "trash", role: .destructive) {
                                store.burnOtp(item)
                            }
                        }
                        .contextMenu {
                            Button("Copy and delete", systemImage: "doc.on.doc.fill") { store.copyAndBurnOtp(item) }
                            Button("Copy code", systemImage: "doc.on.doc") { store.copyOtp(item) }
                            Button(
                                store.isOtpMasked(item) ? "Show code" : "Hide code",
                                systemImage: store.isOtpMasked(item) ? "eye" : "eye.slash"
                            ) {
                                store.toggleRevealOtp(item)
                            }
                            Button("Delete code", systemImage: "trash", role: .destructive) { store.burnOtp(item) }
                            Menu("Not a code", systemImage: "hand.raised.slash") {
                                NotACodeButtons { store.dismissOtp(item, suppressSender: $0) }
                            }
                            Button("Show details", systemImage: "info.circle") { open(item) }
                        }
                    } else {
                        InlineStreamRow(
                            item: item,
                            maskCode: (selecting && store.otpConfig.maskByDefault) || store.isOtpMasked(item),
                            isExpanded: !selecting && expandedItemID == item.id,
                            selection: store.selected.firstIndex(of: item.id).map { $0 + 1 },
                            receiptState: store.deliveryReceiptState(for: item),
                            receiptEntries: store.peerReceiptBreakdown(for: item),
                            attachmentStatus: cardAttachmentStatus(for: item),
                            isDownloading: store.downloadingItemIDs.contains(item.id),
                            isExtractingOCR: store.extractingOcrIDs.contains(item.id),
                            downloadPolicy: store.clipboardPolicyState.effective,
                            localDeviceID: store.currentLocalDeviceID,
                            onTapRow: {
                                if selecting {
                                    store.toggleSelection(item.id)
                                } else {
                                    withAnimation(USMotion.accordion(reduceMotion: reduceMotion)) {
                                        expandedItemID = (expandedItemID == item.id) ? nil : item.id
                                    }
                                    if expandedItemID == item.id {
                                        if showsDetailPane { open(item) }
                                        store.refreshDeliveryStatus(for: item.id)
                                    }
                                }
                            },
                            onCopyPrimary: { store.copy(item) },
                            onCopyPlainText: { store.copyPlainText(item) },
                            onCopyValue: { value, toast in
                                store.copyDerivedText(value, from: item, toast: toast)
                            },
                            onCopyDerived: { toast, derive in store.copyDerived(from: item, toast: toast, derive) },
                            onDownload: { store.downloadAttachmentInBackground(item) },
                            onKeepOffline: { store.keepItemOfflineInBackground(item) },
                            onRaiseLimit: { store.raiseAutoSyncLimit(to: item.nextSuggestedSizeLimitBytes) },
                            onExtractOCR: { store.extractImageOcrInBackground(item) },
                            onOpenURL: { url in store.whenVisible(item.id) { openURL(url) } },
                            onTogglePin: { store.togglePin(item) },
                            onShare: { shareItem = item },
                            onOpenDetails: { open(item) },
                            onInspectReceipt: { store.refreshDeliveryStatus(for: item.id) }
                        )
                        .padding(.trailing, showsHandle(item.id) ? 48 : 0)
                        .overlay(alignment: .trailing) { dragHandle(for: item.id) }
                        .id(item.id)
                        .listRowInsets(EdgeInsets(top: 1, leading: 8, bottom: 1, trailing: 8))
                        .listRowSeparatorTint(UniSyncTokens.color("border.subtle", effectiveScheme))
                        .listRowBackground(Color.clear)
                        .swipeActions(edge: .leading) {
                            if !selecting {
                                pinButton(item)
                                    .tint(UniSyncTokens.color("status.warning.solid", .light))
                            }
                        }
                        .swipeActions {
                            if !selecting {
                                Button("Delete", systemImage: "trash", role: item.pinned ? nil : .destructive) { delete(item) }
                                    .disabled(store.nativeMode && !store.nativeReady)
                                Button("Share", systemImage: "square.and.arrow.up") { shareItem = item }
                                    .tint(appearance.accent.whiteTextFill(for: effectiveScheme))
                            }
                        }
                        .contextMenu {
                            if !selecting { itemContextMenu(for: item) }
                        }
                    }
                }
                historyFooter
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
    }

    // MARK: - 2-Column Visual Masonry Surface

    private var masonryContent: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if !store.clipboardQueueEntries.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Queued from share")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            .padding(.horizontal, 4)
                        ForEach(store.clipboardQueueEntries) { entry in
                            SharedQueueEntryRow(entry: entry)
                                .padding(12)
                                .background(
                                    UniSyncTokens.color("surface.raised", effectiveScheme),
                                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                                )
                        }
                    }
                }

                if store.filtered.isEmpty && !store.loadingHistory && !store.historyError && !store.refreshFailed {
                    emptyStateView
                        .padding(.top, 36)
                } else {
                    LazyVGrid(columns: masonryColumns, spacing: 10) {
                        ForEach(store.filtered) { item in
                            MasonryClipTile(
                                item: item,
                                selection: store.selected.firstIndex(of: item.id).map { $0 + 1 },
                                maskedOtp: (selecting && store.otpConfig.maskByDefault) || store.isOtpMasked(item),
                                receiptState: store.deliveryReceiptState(for: item),
                                receiptEntries: store.peerReceiptBreakdown(for: item),
                                isDownloading: store.downloadingItemIDs.contains(item.id),
                                isExtractingOCR: store.extractingOcrIDs.contains(item.id),
                                downloadPolicy: store.clipboardPolicyState.effective,
                                localDeviceID: store.currentLocalDeviceID,
                                onTapTile: {
                                    if selecting {
                                        store.toggleSelection(item.id)
                                    } else {
                                        open(item)
                                    }
                                },
                                onSmartAction: { performQuickSmartAction(for: item) },
                                onInspectReceipt: { store.refreshDeliveryStatus(for: item.id) }
                            )
                            .padding(.bottom, showsHandle(item.id) ? 48 : 0)
                            .overlay(alignment: .bottomTrailing) { dragHandle(for: item.id) }
                            .id(item.id)
                            .contextMenu {
                                if !selecting { itemContextMenu(for: item) }
                            }
                        }
                    }
                }
                historyFooter
            }
            .padding(.horizontal, 16)
            .padding(.top, 10)
            .padding(.bottom, 20)
        }
    }

    @ViewBuilder
    private var historyFooter: some View {
        if store.loadingHistory {
            ProgressView("Loading clips…")
                .frame(maxWidth: .infinity, minHeight: 44)
        } else if store.refreshFailed {
            Button("Couldn’t refresh. Try again") { store.refresh() }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                .accessibilityIdentifier("clipboard.retryRefresh")
        } else if store.historyError || store.historyCursor != nil {
            Button(store.historyError ? "Couldn’t load more. Try again" : "Load more clips") {
                store.loadHistory()
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            .accessibilityIdentifier("clipboard.loadMore")
        }
    }

    private func resetTimeline() {
        timeline = EdgeTimelineState()
        timelineVisible = false
        scrubDate = nil
        scrubIndex = 0
    }

    private func recordMotion() {
        timeline.moved()
        timelineVisible = true
    }

    private func isTimelineScrub(_ gesture: DragGesture.Value) -> Bool {
        timelineEnabled && timelineVisible && railFrame.contains(gesture.startLocation)
            && abs(gesture.translation.height) > abs(gesture.translation.width)
    }

    private func timelineDrag(_ proxy: ScrollViewProxy) -> some Gesture {
        DragGesture(minimumDistance: 5, coordinateSpace: .global)
            .updating($scrubbing) { gesture, state, _ in
                state = isTimelineScrub(gesture)
            }
            .onChanged { gesture in
                guard isTimelineScrub(gesture) else { return }
                let clips = store.filtered
                let fraction = (gesture.location.y - railFrame.minY) / railFrame.height
                guard let index = EdgeTimelineState.index(fraction: fraction, count: clips.count) else { return }
                scrubIndex = index
                scrubDate = clips[index].copiedAt
                proxy.scrollTo(clips[index].id, anchor: .top)
            }
    }

    private func timelineRail(_ proxy: ScrollViewProxy) -> some View {
        GeometryReader { geometry in
            Capsule().fill(.secondary.opacity(0.45)).frame(width: 5)
                .padding(.vertical, 8)
                .frame(width: 44, height: geometry.size.height)
                .contentShape(Rectangle())
                .overlay(alignment: side == .right ? .trailing : .leading) {
                    if let scrubDate {
                        Text(scrubDate, format: .dateTime.month().day().hour().minute())
                            .font(.caption.monospacedDigit()).fixedSize().padding(8)
                            .floatingSurface(Capsule(), scheme: effectiveScheme)
                            .offset(x: side == .right ? -26 : 26)
                    }
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Clipboard timeline")
                .accessibilityValue(scrubDate?.formatted(date: .abbreviated, time: .shortened) ?? "")
                .accessibilityAdjustableAction { direction in
                    let clips = store.filtered
                    guard clips.count > 1 else { return }
                    let delta = direction == .increment ? 1 : -1
                    scrubIndex = min(clips.count - 1, max(0, scrubIndex + delta))
                    scrubDate = clips[scrubIndex].copiedAt
                    proxy.scrollTo(clips[scrubIndex].id, anchor: .top)
                    recordMotion()
                }
        }
        .frame(width: 44, height: 180)
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { railFrame = $0 }
        .allowsHitTesting(voiceOver && timelineEnabled)
        .onDisappear {
            railFrame = .zero
            scrubDate = nil
            timeline.scrubbing = false
        }
    }

    private func showsHandle(_ id: UUID) -> Bool {
        selecting && store.selected.contains(id) && !sending
    }

    private func dragPreview(_ drag: ClipDrag) -> some View {
        GeometryReader { geometry in
            let frame = geometry.frame(in: .global)
            Label("\(drag.ids.count)", systemImage: "doc.on.doc.fill")
                .font(.headline.monospacedDigit())
                .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                .padding(10)
                .background(appearance.accent.solid(for: effectiveScheme), in: Capsule())
                .position(x: min(max(44, drag.location.x - frame.minX), frame.width - 44),
                          y: max(24, drag.location.y - frame.minY - 50))
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    // An in-process gesture keeps clip contents and identifiers out of external drag sessions.
    @ViewBuilder private func dragHandle(for id: UUID) -> some View {
        if showsHandle(id) {
            Image(systemName: "line.3.horizontal")
                .frame(width: 44, height: 44)
                .floatingSurface(Circle(), scheme: effectiveScheme)
                .contentShape(Rectangle())
                .accessibilityLabel("Drag selected clips")
                .accessibilityAction(named: "Add to paste queue") {
                    workspaceSelection = WorkspaceSelection(stack: true, items: store.selected)
                }
                .accessibilityActions {
                    ForEach(store.circle.peers) { peer in
                        Button("Send to \(peer.name)") {
                            confirmation = DeviceDrop(peer: peer, ids: store.selected, mode: .sendOriginals)
                        }
                    }
                }
                .highPriorityGesture(DragGesture(minimumDistance: 0, coordinateSpace: .global)
                    .updating($drag) { gesture, state, _ in
                        state = ClipDrag(source: id, selection: store.selected, location: gesture.location)
                    }
                    .onEnded { gesture in
                        guard let payload = ClipDrag(source: id, selection: store.selected, location: gesture.location),
                              let target = payload.target(in: targets) else { return }
                        switch target {
                        case .queue:
                            workspaceSelection = WorkspaceSelection(stack: true, items: payload.ids)
                        case .device(let peerID):
                            if let peer = store.circle.peers.first(where: { $0.id == peerID }) {
                                confirmation = DeviceDrop(peer: peer, ids: payload.ids, mode: .sendOriginals)
                            }
                        }
                    })
        }
    }

    private func dropTargets(_ payload: ClipDrag) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 92))]) {
            dropCell(.queue, "Paste queue", "square.stack", payload)
            ForEach(store.circle.peers) { peer in
                dropCell(.device(peer.id), peer.name, peer.platformSymbol, payload)
            }
        }
        .padding(10)
        .floatingSurface(RoundedRectangle(cornerRadius: 16, style: .continuous), scheme: effectiveScheme)
        .padding(.horizontal, 10)
        .allowsHitTesting(false)
    }

    private func dropCell(_ target: ClipDrag.Target, _ name: String, _ icon: String, _ payload: ClipDrag) -> some View {
        VStack {
            Image(systemName: icon)
            Text(name).font(.caption.weight(.medium)).lineLimit(2)
        }
        .frame(maxWidth: .infinity, minHeight: 64)
        .background(payload.target(in: targets) == target ? appearance.accent.solid(for: effectiveScheme).opacity(0.2) : .clear,
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .background(GeometryReader { proxy in
            Color.clear.preference(key: DropFrames.self, value: [target: proxy.frame(in: .global)])
        })
    }

    private var deviceSendProgressBar: some View {
        HStack(spacing: 10) {
            ProgressView()
                .controlSize(.small)
            Text(sendProgressText)
                .font(.subheadline)
                .lineLimit(1)
            Spacer(minLength: 8)
            if canCancelSend {
                Button("Cancel") {
                    canCancelSend = false
                    sendProgressText = "Cancelling…"
                    sendTask?.cancel()
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .floatingSurface(RoundedRectangle(cornerRadius: 14, style: .continuous), scheme: effectiveScheme)
        .padding(.horizontal, 12)
        .padding(.bottom, 8)
    }

    private func sendToDevice(_ drop: DeviceDrop) {
        guard !sending else { return }
        sending = true
        canCancelSend = true
        sendProgressText = "Preparing…"
        sendTask = Task {
            defer {
                sendTask = nil
                sending = false
                canCancelSend = false
                sendProgressText = "Preparing…"
                store.refresh()
            }
            do {
                try Task.checkCancellation()
                guard store.circle.peers.contains(where: { $0.id == drop.peer.id }) else {
                    throw SharedBridgeError(message: "Device is no longer paired.")
                }
                let clips = drop.ids.compactMap { id in store.items.first { $0.id == id } }
                var draft = MultiTeamShareState(destination: .circle)
                draft.devices = [drop.peer.id]
                let plan = try draft.circleSharePlan(for: clips, expectedIDs: drop.ids)
                let outcome = try await store.sendStoredClipsToCircle(
                    plan: plan,
                    clips: clips,
                    onPhaseChange: { sendProgressText = $0 },
                    onOffersStarting: { canCancelSend = false }
                )
                store.showToast(
                    outcome.message,
                    symbol: outcome.fullyConfirmed ? "paperplane.fill" : "exclamationmark.triangle.fill",
                    kind: outcome.fullyConfirmed ? .success : .warning
                )
            } catch is CancellationError {
                store.showToast("Send cancelled", symbol: "xmark.circle", kind: .info)
            } catch {
                store.message = error.localizedDescription
            }
        }
    }

    private func syncHistory(_ drop: DeviceDrop) {
        guard !sending else { return }
        sending = true
        canCancelSend = true
        sendProgressText = "Syncing history…"
        sendTask = Task {
            defer {
                sendTask = nil
                sending = false
                canCancelSend = false
                sendProgressText = "Preparing…"
                store.refresh()
            }
            var confirmed = 0
            do {
                for id in drop.ids {
                    try Task.checkCancellation()
                    try await store.requireVisible(id)
                    try Task.checkCancellation()
                }
                guard store.circle.peers.contains(where: { $0.id == drop.peer.id }) else {
                    throw SharedBridgeError(message: "Device is no longer paired.")
                }
                try Task.checkCancellation()
                canCancelSend = false
                for id in drop.ids {
                    guard store.circle.peers.contains(where: { $0.id == drop.peer.id }) else {
                        throw SharedBridgeError(message: "Device is no longer paired.")
                    }
                    let result = try await MobileWorkspace.request("workspace.sync", [
                        "item_id": id.uuidString, "device_id": drop.peer.id
                    ])
                    if result["acknowledged"] as? Bool == true { confirmed += 1 }
                }
                guard confirmed > 0 else {
                    store.message = "No clips were confirmed by \(drop.peer.name). Check that it’s online, then try again."
                    return
                }
                store.showToast(
                    "History confirmed for \(confirmed) of \(drop.ids.count) on \(drop.peer.name)",
                    kind: confirmed == drop.ids.count ? .success : .warning
                )
            } catch is CancellationError {
                store.showToast("Sync cancelled", symbol: "xmark.circle", kind: .info)
            } catch {
                store.message = "\(confirmed) of \(drop.ids.count) reached \(drop.peer.name). Check that it’s on, then try again."
            }
        }
    }

    // MARK: - Helpers & Context Menus

    @ViewBuilder
    private func workspaceActions(_ ids: [UUID]) -> some View {
        Button("Send to team", systemImage: "paperplane") {
            workspaceSelection = WorkspaceSelection(stack: false, items: ids)
        }
        Button("Copied Stack", systemImage: "square.stack") {
            workspaceSelection = WorkspaceSelection(stack: true, items: ids)
        }
    }

    @ViewBuilder
    private func itemContextMenu(for item: PasteItem) -> some View {
        if item.isOtp {
            Button("Copy and delete", systemImage: "doc.on.doc.fill") { store.copyAndBurnOtp(item) }
            Button("Copy code", systemImage: "doc.on.doc") { store.copyOtp(item) }
            Button("Delete code", systemImage: "trash", role: .destructive) { store.burnOtp(item) }
        } else {
            Button("Copy \(item.type.title)", systemImage: "doc.on.doc") { store.copy(item) }
            if item.type == .richHtml || item.type == .url {
                Button("Copy plain text", systemImage: "text.alignleft") { store.copyPlainText(item) }
            }
            Button("Share", systemImage: "square.and.arrow.up") { shareItem = item }
            pinButton(item)
            Button("Show details", systemImage: "info.circle") { open(item) }
            Divider()
            if item.type == .url, let clean = item.cleanURLString, item.hasCleanableTrackingURL {
                Button("Copy clean URL", systemImage: "sparkles") {
                    store.copyDerivedText(clean, from: item, toast: "Copied clean URL")
                }
            }
            if item.type == .color, let parsed = ParsedColor(item.text) {
                Button("Copy OKLCH", systemImage: "paintpalette") {
                    store.copyDerivedText(parsed.oklch, from: item, toast: "Copied OKLCH")
                }
            }
            if item.type == .image {
                Button("Extract text", systemImage: "text.viewfinder") {
                    store.extractImageOcrInBackground(item)
                }
            }
            if (item.type == .file || item.type == .image) && !item.keptOffline {
                Button("Keep offline", systemImage: "arrow.down.to.line.circle") {
                    store.keepItemOfflineInBackground(item)
                }
                .disabled(store.keepingOfflineIDs.contains(item.id))
            }
        }
        workspaceActions([item.id])
        if !item.isOtp {
            Divider()
            Button("Delete", systemImage: "trash", role: item.pinned ? nil : .destructive) { delete(item) }
                .disabled(store.nativeMode && !store.nativeReady)
        }
    }

    private func performQuickSmartAction(for item: PasteItem) {
        if item.isOtp {
            store.copyAndBurnOtp(item)
            return
        }
        switch item.type {
        case .file:
            if item.isHeldAboveSizeLimit(localDeviceId: store.currentLocalDeviceID, downloadPolicy: store.clipboardPolicyState.effective) || !item.cached {
                store.downloadAttachmentInBackground(item)
            } else if !item.keptOffline {
                store.keepItemOfflineInBackground(item)
            } else {
                store.copy(item)
            }
        case .color:
            if let parsed = ParsedColor(item.text) {
                store.copyDerivedText(parsed.oklch, from: item, toast: "Copied OKLCH")
            } else {
                store.copy(item)
            }
        case .image:
            if let ocr = item.ocrText, !ocr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                store.copyDerivedText(ocr, from: item, toast: "Copied text from image")
            } else {
                store.extractImageOcrInBackground(item)
            }
        case .url:
            if let clean = item.cleanURLString, item.hasCleanableTrackingURL {
                store.copyDerivedText(clean, from: item, toast: "Copied clean URL")
            } else {
                store.copy(item)
            }
        case .code:
            store.copy(item)
        case .richHtml:
            store.copy(item)
        case .plainText:
            if ClipJSON.parsed(item) != nil {
                store.copyDerived(from: item, toast: "Copied pretty JSON") { $0.prettyPrintedJSON() }
            } else if item.decodedJWT() != nil {
                store.copyDerived(from: item, toast: "Copied token contents") { $0.decodedJWT()?.payloadJSON }
            } else {
                store.copy(item)
            }
        }
    }

    private var filtering: Bool {
        store.selectedPeerFilterID != nil || !store.query.isEmpty || store.pinnedOnly || store.filter != .all
    }

    private var emptyStateView: some View {
        ContentUnavailableView {
            Label(emptyTitle, systemImage: store.pinnedOnly ? "pin" : store.filter == .all ? "doc.on.clipboard" : store.filter.symbol)
        } description: {
            Text(emptyDescription).foregroundStyle(.secondaryText)
        } actions: {
            if filtering {
                Button("Show all clips") {
                    store.query = ""
                    store.selectedPeerFilterID = nil
                    store.pinnedOnly = false
                    store.filter = .all
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
            } else {
                Button("Import a file") { importing = true }
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                if store.circle.peers.isEmpty {
                    Button("Pair a device") { store.showCircle = true }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                        .accessibilityIdentifier("clipboard.empty.pair")
                }
            }
        }
    }

    private var cardRowBackground: some View {
        UniSyncTokens.color("surface.raised", effectiveScheme)
    }

    private func cardAttachmentStatus(for item: PasteItem) -> PasteCardAttachmentStatus? {
        guard item.type == .file || item.type == .image else { return nil }
        if store.downloadingItemIDs.contains(item.id) {
            return .downloading
        }
        if store.keepingOfflineIDs.contains(item.id) {
            return .savingOffline
        }
        if let error = store.itemErrors[item.id] {
            return .error(error)
        }
        if item.keptOffline {
            return .keptOffline
        }
        if item.cached {
            return .cached
        }
        if store.canAutoDownload(item) {
            return .waiting(sourceDevice: item.sourceDevice, peerOnline: sourceIsOnline(item))
        }
        return .onDemand
    }

    private func sourceIsOnline(_ item: PasteItem) -> Bool {
        store.circle.peers.contains { $0.online && ($0.deviceId == item.originDeviceId || $0.name == item.sourceDevice) }
    }

    private func pinButton(_ item: PasteItem) -> some View {
        Button(item.pinned ? "Unpin" : "Pin", systemImage: item.pinned ? "pin.slash" : "pin") { store.togglePin(item) }
    }

    private var emptyTitle: String {
        if !store.query.isEmpty { return "No matches" }
        if store.selectedPeerFilterID != nil { return "No clips from this device" }
        if store.pinnedOnly { return "No pinned clips" }
        return store.filter == .all ? "No clips yet" : "No \(store.filter.title.lowercased())"
    }

    private var emptyDescription: String {
        if !store.query.isEmpty { return "Try another word, or show all clips." }
        if store.pinnedOnly { return "Pin a clip to find it here." }
        if filtering { return "Nothing here matches what you chose." }
        return "Tap the Paste button above, share from another app, or import a file."
    }

    private func delete(_ item: PasteItem) {
        // The row can be older than the store when the clip was pinned a moment ago.
        let current = store.items.first { $0.id == item.id } ?? item
        if current.pinned { pinnedDeletion = current } else { store.delete(current) }
    }
}

// MARK: - Zero-Eye-Travel Inline Stream Row + Recessed Accordion Drawer

struct InlineStreamRow: View {
    let item: PasteItem
    let maskCode: Bool
    let isExpanded: Bool
    var selection: Int? = nil
    let receiptState: DeliveryReceiptState
    let receiptEntries: [PeerReceiptEntry]
    var attachmentStatus: PasteCardAttachmentStatus? = nil
    var isDownloading: Bool = false
    var isExtractingOCR: Bool = false
    let downloadPolicy: ClipboardDownloadPolicy
    let localDeviceID: String?

    let onTapRow: () -> Void
    let onCopyPrimary: () -> Void
    let onCopyPlainText: () -> Void
    let onCopyValue: (String, String) -> Void
    /// Copies a value worked out from the whole clip, because `item.text` is only a preview of a large one.
    let onCopyDerived: (String, @escaping @Sendable (PasteItem) -> String?) -> Void
    let onDownload: () -> Void
    let onKeepOffline: () -> Void
    let onRaiseLimit: () -> Void
    let onExtractOCR: () -> Void
    let onOpenURL: (URL) -> Void
    let onTogglePin: () -> Void
    let onShare: () -> Void
    let onOpenDetails: () -> Void
    let onInspectReceipt: () -> Void

    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var showDecodedStructuredPayload = false

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var isSelected: Bool { selection != nil }
    private var isOverLimit: Bool {
        item.isHeldAboveSizeLimit(localDeviceId: localDeviceID, downloadPolicy: downloadPolicy)
    }

    private var rowDisplayTitle: String {
        if maskCode, let otp = item.otpInfo { return otp.maskedDisplayCode }
        if item.type == .file { return item.fileName ?? item.text }
        if item.type == .image {
            let trimmed = item.text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? (item.fileName ?? "Image") : trimmed
        }
        if item.type == .color, let parsed = ParsedColor(item.text) {
            return parsed.hex
        }
        return item.text.replacingOccurrences(of: "\n", with: " ")
    }

    private var subtitleMeta: String {
        var parts: [String] = [item.sourceDevice]
        if let app = item.sourceApp, !app.isEmpty {
            parts.append(app)
        }
        if item.type == .file, let bytes = item.byteSize, bytes > 0 {
            parts.append(ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file))
        } else if item.type == .code, let lang = item.codeLanguage, !lang.isEmpty {
            parts.append(lang.lowercased())
        } else if item.type == .color, let parsed = ParsedColor(item.text) {
            parts.append(parsed.oklch)
        }
        return parts.joined(separator: " · ")
    }

    private var age: some View {
        ClipAge(date: item.copiedAt)
            .font(.caption.monospacedDigit())
            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
            .lineLimit(1)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            // Collapsed / Header Row (Zero Eye-Travel)
            HStack(spacing: 0) {
                Button(action: onTapRow) {
                    HStack(alignment: .center, spacing: 10) {
                        leadingGlyph

                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 5) {
                                Text(rowDisplayTitle)
                                    .font(item.type == .code || item.type == .color
                                          ? .system(.subheadline, design: .monospaced).weight(.medium)
                                          : .subheadline.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .lineLimit(typeSize.isAccessibilitySize ? 3 : isExpanded || typeSize > .large ? 2 : 1)
                                    .multilineTextAlignment(.leading)
                                    .fixedSize(horizontal: false, vertical: true)

                                if item.pinned {
                                    Image(systemName: "pin.fill")
                                        .font(.caption)
                                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                        .accessibilityHidden(true)
                                }
                            }

                            let metadata = typeSize > .large
                                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
                                : AnyLayout(HStackLayout(spacing: 6))
                            metadata {
                                Text(subtitleMeta)
                                    .font(.caption)
                                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                    .multilineTextAlignment(.leading)
                                    // A list squeezes a row that asks for more height, and would cut a long device name.
                                    .fixedSize(horizontal: false, vertical: true)

                                // Beside the name it would leave too little width and break words in half.
                                if typeSize.isAccessibilitySize { age }

                                if isOverLimit {
                                    Text("Too large to download")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                                        .padding(.horizontal, 5)
                                        .padding(.vertical, 1)
                                        .background(UniSyncTokens.color("e2ee.attention.bg", effectiveScheme), in: Capsule())
                                } else if item.hasCleanableTrackingURL {
                                    Text("Tracking link")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                        .padding(.horizontal, 5)
                                        .padding(.vertical, 1)
                                        .background(appearance.accent.color("subtle", for: effectiveScheme), in: Capsule())
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)

                        if !typeSize.isAccessibilitySize { age.layoutPriority(1) }
                    }
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("clipboard.row.\(item.type.rawValue).\(item.id.uuidString)")
                .accessibilityHint(isExpanded ? "Double-tap to collapse inline drawer" : "Double-tap to expand inline preview and actions")

                DeliveryReceiptBadge(
                    state: receiptState,
                    entries: receiptEntries,
                    schemeOverride: effectiveScheme,
                    compactLayout: true,
                    onOpenPopover: onInspectReceipt
                )

                Button(action: onTapRow) {
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(
                            isExpanded
                                ? UniSyncTokens.color("text.primary", effectiveScheme)
                                : UniSyncTokens.color("text.tertiary", effectiveScheme)
                        )
                        .rotationEffect(.degrees(isExpanded ? 180 : 0))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHidden(true)
            }
            .padding(.leading, 12)
            .padding(.vertical, 4)

            // Recessed Inline Preview & Dynamic Action Drawer (0px Horizontal Eye Travel!)
            if isExpanded {
                VStack(alignment: .leading, spacing: 10) {
                    Rectangle()
                        .fill(UniSyncTokens.color("border.subtle", effectiveScheme))
                        .frame(height: 0.5)

                    inlineRichPreview

                    inlineSmartActionsBar

                    if !item.resolvedDetectedEntities.isEmpty {
                        DetectedEntityActionsBar(
                            entities: item.resolvedDetectedEntities,
                            onCopy: onCopyValue,
                            onOpenURL: onOpenURL
                        )
                    }

                    inlineMetadataFooter
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 12)
                .background(UniSyncTokens.color("surface.recess", effectiveScheme))
                .transition(reduceMotion ? .opacity : .opacity.combined(with: .move(edge: .top)))
            }
        }
        .background(isSelected ? appearance.accent.color("subtle", for: effectiveScheme) :
                    (isExpanded ? UniSyncTokens.color("surface.recess", effectiveScheme) : .clear),
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    @ViewBuilder
    private var leadingGlyph: some View {
        if let selection {
            Text("\(selection)")
                .font(.caption.weight(.semibold).monospacedDigit())
                .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                .frame(width: 26, height: 26)
                .background(appearance.accent.solid(for: effectiveScheme), in: Circle())
        } else if item.type == .color, let parsed = ParsedColor(item.text) {
            Circle()
                .fill(parsed.color)
                .frame(width: 24, height: 24)
                .overlay(Circle().stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1))
                .accessibilityLabel(item.type.title)
        } else if item.type == .image, let data = item.data {
            ClipThumbnail(id: item.id, data: data, maxPixelSize: 120) { Image(systemName: item.type.symbol) }
                .frame(width: 30, height: 30)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                )
                .accessibilityLabel(item.type.title)
        } else {
            Image(systemName: item.type.symbol)
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                .frame(width: 28, height: 28)
                .background(
                    UniSyncTokens.color("surface.overlay", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .accessibilityLabel(item.type.title)
        }
    }

    @ViewBuilder
    private var inlineRichPreview: some View {
        switch item.type {
        case .color:
            if let parsed = ParsedColor(item.text) {
                let onWhite = parsed.contrastRatio(againstWhite: true)
                let onBlack = parsed.contrastRatio(againstWhite: false)
                HStack(spacing: 12) {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(parsed.color)
                        .frame(width: 44, height: 44)
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                        )
                    VStack(alignment: .leading, spacing: 3) {
                        Text(parsed.hex)
                            .font(.system(.subheadline, design: .monospaced).weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        Text(parsed.oklch)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .lineLimit(1)
                        Text(String(format: "White %.1f:1%@ · Black %.1f:1%@",
                                    onWhite, onWhite >= 4.5 ? " AA" : "",
                                    onBlack, onBlack >= 4.5 ? " AA" : ""))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                }
            }

        case .image:
            VStack(alignment: .leading, spacing: 8) {
                if let data = item.data {
                    ClipThumbnail(id: item.id, data: data, maxPixelSize: 1200) { Color.clear }
                        .frame(maxWidth: .infinity)
                        .frame(height: 152)
                        .clipped()
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                        )
                }
                if let w = item.imageWidth, let h = item.imageHeight, w > 0, h > 0 {
                    let sizeText = item.byteSize.map {
                        " · \(ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file))"
                    } ?? ""
                    Text("\(w) × \(h)\(sizeText)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }
                if isExtractingOCR {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.mini)
                        Text("Extracting text on-device…")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                } else if let ocr = item.ocrText, !ocr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    HStack(alignment: .top, spacing: 8) {
                        Text(ocr)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Button("Copy") {
                            onCopyValue(ocr, "Copied text from image")
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                        .buttonStyle(MinimumTargetButtonStyle())
                    }
                    .padding(8)
                    .background(
                        UniSyncTokens.color("surface.sunken", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                    )
                }
            }

        case .file:
            VStack(alignment: .leading, spacing: 6) {
                if isOverLimit {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.down.circle.dotted")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                            .accessibilityHidden(true)
                        Text("Larger than your \(ClipboardDownloadPolicy.formatLimit(downloadPolicy.limitBytes)) automatic download limit")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                    }
                } else if let status = attachmentStatus {
                    inlineAttachmentStatus(status)
                }
                if isDownloading {
                    ProgressView("Downloading from \(item.sourceDevice)…")
                        .font(.caption)
                }
            }

        case .code:
            Text(item.text)
                .font(.system(.footnote, design: .monospaced))
                .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                .lineLimit(6)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(10)
                .background(
                    UniSyncTokens.color("code.bg", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                )

        case .url:
            VStack(alignment: .leading, spacing: 4) {
                if let domain = UniSyncURLCleaner.displayDomain(from: item.text) {
                    Label(domain, systemImage: "globe")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("contentType.url", effectiveScheme))
                }
                Text(item.text)
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .lineLimit(2)
                    .truncationMode(.middle)
                if item.hasCleanableTrackingURL, let cleaned = item.cleanURLString {
                    HStack(spacing: 4) {
                        Image(systemName: "sparkles")
                            .font(.caption)
                            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                            .accessibilityHidden(true)
                        Text("Clean: \(cleaned)")
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
            }

        case .richHtml, .plainText:
            VStack(alignment: .leading, spacing: 6) {
                if let jwt = item.decodedJWT() {
                    HStack(spacing: 6) {
                        UniSyncPill(
                            text: jwt.summary,
                            symbol: "key.viewfinder",
                            variant: jwt.isExpired == true ? .status("attention") : .status("online")
                        )
                    }
                    if showDecodedStructuredPayload {
                        Text(jwt.payloadJSON)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                            .lineLimit(8)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                            .background(
                                UniSyncTokens.color("code.bg", effectiveScheme),
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                            )
                    }
                } else if let json = ClipJSON.parsed(item) {
                    UniSyncPill(text: "JSON \(json.summary)", symbol: "curlybraces", variant: .accent)
                    Text(showDecodedStructuredPayload ? json.pretty : item.text)
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                        .lineLimit(showDecodedStructuredPayload ? 8 : 3)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(8)
                        .background(
                            UniSyncTokens.color("code.bg", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                } else {
                    Text(item.text)
                        .font(.subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(6)
                        .multilineTextAlignment(.leading)
                }
            }
        }
    }

    @ViewBuilder
    private var inlineSmartActionsBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                switch item.type {
                case .file:
                    if isOverLimit || !item.cached {
                        inlineChip(
                            item.primarySmartActionTitle(localDeviceId: localDeviceID, downloadPolicy: downloadPolicy),
                            symbol: "arrow.down.circle.fill",
                            prominent: true,
                            action: onDownload
                        )
                        .disabled(isDownloading)
                        if !item.keptOffline {
                            inlineChip("Keep offline", symbol: "arrow.down.to.line.circle", action: onKeepOffline)
                        }
                        if isOverLimit {
                            let suggested = ClipboardDownloadPolicy.formatLimit(item.nextSuggestedSizeLimitBytes)
                            inlineChip("Raise to \(suggested)", symbol: "arrow.up.circle", action: onRaiseLimit)
                        }
                    } else {
                        inlineChip("Copy file", symbol: "doc.on.doc", prominent: true, action: onCopyPrimary)
                        if !item.keptOffline {
                            inlineChip("Keep offline", symbol: "arrow.down.to.line.circle", action: onKeepOffline)
                        }
                        inlineChip("Share", symbol: "square.and.arrow.up", action: onShare)
                    }

                case .color:
                    if let parsed = ParsedColor(item.text) {
                        inlineChip("Copy HEX", symbol: "eyedropper", prominent: true) {
                            onCopyValue(parsed.hex, "Copied \(parsed.hex)")
                        }
                        inlineChip("OKLCH", symbol: "paintpalette") {
                            onCopyValue(parsed.oklch, "Copied OKLCH")
                        }
                        inlineChip("RGB", symbol: "slider.horizontal.3") {
                            onCopyValue(parsed.rgb, "Copied RGB")
                        }
                        inlineChip("CSS variable", symbol: "chevron.left.forwardslash.chevron.right") {
                            onCopyValue("--color-token: \(parsed.hex);", "Copied CSS variable")
                        }
                    } else {
                        inlineChip("Copy color", symbol: "doc.on.doc", prominent: true, action: onCopyPrimary)
                    }

                case .image:
                    inlineChip(
                        isExtractingOCR ? "Extracting…" : "Extract text",
                        symbol: "text.viewfinder",
                        prominent: true,
                        action: onExtractOCR
                    )
                    .disabled(isExtractingOCR)
                    inlineChip("Copy image", symbol: "doc.on.doc", action: onCopyPrimary)
                    if !item.keptOffline {
                        inlineChip("Keep offline", symbol: "arrow.down.to.line.circle", action: onKeepOffline)
                    }

                case .url:
                    if item.hasCleanableTrackingURL, let clean = item.cleanURLString {
                        inlineChip("Copy clean URL", symbol: "sparkles", prominent: true) {
                            onCopyValue(clean, "Copied clean URL")
                        }
                        inlineChip("Original", symbol: "doc.on.doc", action: onCopyPrimary)
                    } else {
                        inlineChip("Copy link", symbol: "doc.on.doc", prominent: true, action: onCopyPrimary)
                    }
                    if let clean = item.cleanURLString, let url = URL(string: clean) {
                        inlineChip("Open", symbol: "safari") { onOpenURL(url) }
                    }

                case .code:
                    inlineChip(
                        item.primarySmartActionTitle(localDeviceId: localDeviceID, downloadPolicy: downloadPolicy),
                        symbol: "doc.on.doc",
                        prominent: true,
                        action: onCopyPrimary
                    )
                    inlineChip("Markdown", symbol: "text.badge.checkmark") {
                        onCopyDerived("Copied Markdown fence") { $0.markdownCodeFence }
                    }
                    inlineChip("Plain", symbol: "text.alignleft", action: onCopyPlainText)

                case .richHtml:
                    inlineChip("Copy formatted", symbol: "textformat", prominent: true, action: onCopyPrimary)
                    inlineChip("Copy plain", symbol: "text.alignleft", action: onCopyPlainText)

                case .plainText:
                    if item.decodedJWT() != nil {
                        inlineChip(showDecodedStructuredPayload ? "Hide contents" : "Decode JWT", symbol: "key.viewfinder", prominent: true) {
                            withAnimation(USMotion.accordion(reduceMotion: reduceMotion)) {
                                showDecodedStructuredPayload.toggle()
                            }
                        }
                        inlineChip("Copy claims", symbol: "doc.on.doc") {
                            onCopyDerived("Copied token contents") { $0.decodedJWT()?.payloadJSON }
                        }
                        inlineChip("Copy raw", symbol: "text.alignleft", action: onCopyPrimary)
                    } else if ClipJSON.parsed(item) != nil {
                        inlineChip("Copy pretty JSON", symbol: "curlybraces", prominent: true) {
                            onCopyDerived("Copied pretty JSON") { $0.prettyPrintedJSON() }
                        }
                        inlineChip(showDecodedStructuredPayload ? "Compact" : "Inspect", symbol: "eye") {
                            withAnimation(USMotion.accordion(reduceMotion: reduceMotion)) {
                                showDecodedStructuredPayload.toggle()
                            }
                        }
                    } else {
                        inlineChip("Copy text", symbol: "doc.on.doc", prominent: true, action: onCopyPrimary)
                        inlineChip(item.pinned ? "Unpin" : "Pin", symbol: item.pinned ? "pin.slash" : "pin", action: onTogglePin)
                    }
                }

                inlineChip("Details", symbol: "info.circle", action: onOpenDetails)
                    .accessibilityIdentifier("inline.openDetails")
            }
        }
    }

    private func inlineChip(
        _ title: String,
        symbol: String,
        prominent: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                Image(systemName: symbol)
                    .font(.caption.weight(.semibold))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.caption.weight(.semibold))
                    .lineLimit(1)
            }
            .foregroundStyle(
                prominent
                    ? appearance.accent.fg(for: effectiveScheme)
                    : UniSyncTokens.color("text.primary", effectiveScheme)
            )
            .padding(.horizontal, 10)
            .frame(minHeight: 34)
            .background(
                prominent
                    ? appearance.accent.color("subtle", for: effectiveScheme)
                    : UniSyncTokens.color("surface.overlay", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .stroke(
                        prominent
                            ? appearance.accent.color("border", for: effectiveScheme)
                            : UniSyncTokens.color("border.default", effectiveScheme),
                        lineWidth: 1
                    )
            )
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var inlineMetadataFooter: some View {
        HStack(spacing: 8) {
            HStack(spacing: 5) {
                DeliveryReceiptMark(state: receiptState, scheme: effectiveScheme)
                Text(receiptState.shortCountLabel)
                    .font(.system(.caption, design: .monospaced).weight(.medium))
                    .monospacedDigit()
            }
            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))

            if !item.tags.isEmpty {
                Text("·")
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                Text(item.tags.prefix(2).joined(separator: ", "))
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .lineLimit(1)
            }

            Spacer(minLength: 4)

            Text(item.sourceDevice)
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                .lineLimit(1)
        }
        .padding(.top, 2)
    }

    @ViewBuilder
    private func inlineAttachmentStatus(_ status: PasteCardAttachmentStatus) -> some View {
        switch status {
        case .downloading:
            Label("Downloading…", systemImage: "arrow.down.circle")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.info.fg", effectiveScheme))
        case .savingOffline:
            Label("Saving offline…", systemImage: "arrow.down.to.line.circle")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
        case .keptOffline:
            Label("Kept offline", systemImage: "checkmark.circle.fill")
                .font(.caption.weight(.medium))
                .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
        case .cached:
            Label("On this device", systemImage: "internaldrive")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
        case .waiting(let source, let online):
            Label(online ? "Waiting to download…" : "Waiting for \(source)", systemImage: "icloud.and.arrow.down")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.info.fg", effectiveScheme))
        case .onDemand:
            Label("Available on demand from \(item.sourceDevice)", systemImage: "icloud.and.arrow.down")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
        case .error(let message):
            Label(message, systemImage: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
        }
    }
}

// MARK: - 2-Column Visual Masonry Tile (Paste-Style Tactile Visual Cards)

struct MasonryClipTile: View {
    let item: PasteItem
    var selection: Int? = nil
    let maskedOtp: Bool
    let receiptState: DeliveryReceiptState
    let receiptEntries: [PeerReceiptEntry]
    var isDownloading: Bool = false
    var isExtractingOCR: Bool = false
    let downloadPolicy: ClipboardDownloadPolicy
    let localDeviceID: String?

    let onTapTile: () -> Void
    let onSmartAction: () -> Void
    let onInspectReceipt: () -> Void

    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dynamicTypeSize) private var typeSize

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var isSelected: Bool { selection != nil }

    var body: some View {
        Group {
            if item.type == .color, let parsed = ParsedColor(item.text) {
                colorTile(parsed)
            } else if item.type == .image, let data = item.data {
                imageTile(data)
            } else if let otp = item.otpInfo {
                otpTile(otp)
            } else {
                standardTile
            }
        }
        .overlay(alignment: .topTrailing) {
            if let selection {
                Text("\(selection)")
                    .font(.caption.weight(.semibold).monospacedDigit())
                    .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                    .frame(width: 24, height: 24)
                    .background(appearance.accent.solid(for: effectiveScheme), in: Circle())
                    .padding(8)
            }
        }
    }

    private func colorTile(_ parsed: ParsedColor) -> some View {
        let onWhite = parsed.contrastRatio(againstWhite: true)
        let onBlack = parsed.contrastRatio(againstWhite: false)
        let useWhiteInk = onWhite >= onBlack
        let fg = useWhiteInk ? Color.white : Color(hex: "#11141A")
        let wcagText = String(format: "%.1f:1 %@", max(onWhite, onBlack), max(onWhite, onBlack) >= 4.5 ? "AA" : "")

        return VStack(alignment: .leading, spacing: 8) {
            Button(action: onTapTile) {
                VStack(alignment: .leading, spacing: 6) {
                    Text("\(item.sourceApp ?? item.sourceDevice) · \(wcagText)")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(fg.opacity(0.84))
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    Text(parsed.hex)
                        .font(.system(.headline, design: .monospaced).weight(.semibold))
                        .foregroundStyle(fg)
                        .lineLimit(1)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            HStack(spacing: 4) {
                Button(action: onSmartAction) {
                    Text("Copy OKLCH")
                        .font(.system(.caption, design: .monospaced).weight(.semibold))
                        .foregroundStyle(fg)
                        .minimumTouchTarget()
                }
                .buttonStyle(.plain)
                Spacer(minLength: 2)
                DeliveryReceiptBadge(
                    state: receiptState,
                    entries: receiptEntries,
                    schemeOverride: effectiveScheme,
                    invertedOnVibrantFill: useWhiteInk,
                    compactLayout: true,
                    onOpenPopover: onInspectReceipt
                )
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, minHeight: 118, alignment: .leading)
        .background(parsed.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isSelected ? appearance.accent.solid(for: effectiveScheme) : Color.white.opacity(0.16),
                    lineWidth: isSelected ? 2 : 1
                )
        )
    }

    private func imageTile(_ data: Data) -> some View {
        ZStack(alignment: .bottom) {
            Button(action: onTapTile) {
                ClipThumbnail(id: item.id, data: data, maxPixelSize: 1200) { Color.clear }
                    .frame(maxWidth: .infinity)
                    .frame(height: 168)
                    .clipped()
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("clipboard.row.\(item.type.rawValue).\(item.id.uuidString)")
            .accessibilityLabel("Image, \(item.fileName ?? "no name")")

            LinearGradient(
                colors: [.clear, Color.black.opacity(0.72)],
                startPoint: .top,
                endPoint: .bottom
            )
            .frame(height: 68)
            .allowsHitTesting(false)

            HStack(spacing: 6) {
                Button(action: onSmartAction) {
                    HStack(spacing: 4) {
                        // Two columns at the larger sizes leave no room for the icon beside the words.
                        if typeSize < .xLarge || typeSize.isAccessibilitySize {
                            Image(systemName: "text.viewfinder")
                                .accessibilityHidden(true)
                        }
                        Text(isExtractingOCR ? "Extracting…" : (item.ocrText?.isEmpty == false ? "Copy text" : "Extract text"))
                            .multilineTextAlignment(.leading)
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(Color.white)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 4)
                    .background(Color.white.opacity(0.18), in: Capsule())
                    .minimumTouchTarget()
                }
                .buttonStyle(.plain)
                .disabled(isExtractingOCR)
                .layoutPriority(1)

                Spacer(minLength: 2)

                DeliveryReceiptBadge(
                    state: receiptState,
                    entries: receiptEntries,
                    schemeOverride: .dark,
                    invertedOnVibrantFill: true,
                    compactLayout: true,
                    onOpenPopover: onInspectReceipt
                )
            }
            .padding(.horizontal, 10)
            .padding(.bottom, 8)
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isSelected
                        ? appearance.accent.solid(for: effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: isSelected ? 2 : 1
                )
        )
    }

    private func otpTile(_ otp: OtpInfo) -> some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let countdown = item.formattedOtpCountdown(at: context.date)
            VStack(alignment: .leading, spacing: 8) {
                Button(action: onTapTile) {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 4) {
                            Text(otp.displayServiceName)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .lineLimit(1)
                            Spacer(minLength: 2)
                            if let countdown {
                                Text(countdown)
                                    .font(.caption.weight(.semibold).monospacedDigit())
                                    .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            }
                        }
                        OtpCodeText(otp: otp, masked: maskedOtp)
                            .font(.system(.title3, design: .monospaced).weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(1)
                            .minimumScaleFactor(0.75)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                HStack(spacing: 4) {
                    Button(action: onSmartAction) {
                        Text("Copy and delete")
                            .font(.system(.caption, design: .monospaced).weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            .minimumTouchTarget()
                    }
                    .buttonStyle(.plain)
                    Spacer(minLength: 2)
                    DeliveryReceiptBadge(
                        state: receiptState,
                        entries: receiptEntries,
                        schemeOverride: effectiveScheme,
                        compactLayout: true,
                        onOpenPopover: onInspectReceipt
                    )
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: 118, alignment: .leading)
            .background(
                UniSyncTokens.color("surface.raised", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1.25)
            )
        }
    }

    private var standardTile: some View {
        let overLimit = item.isHeldAboveSizeLimit(localDeviceId: localDeviceID, downloadPolicy: downloadPolicy)
        let actionLabel: String = {
            if isDownloading { return "Pulling…" }
            if item.type == .file && (overLimit || !item.cached) { return "Download" }
            if item.type == .url && item.hasCleanableTrackingURL { return "Clean URL" }
            if item.type == .code { return "Copy code" }
            if item.decodedJWT() != nil { return "Token contents" }
            if ClipJSON.parsed(item) != nil { return "Pretty JSON" }
            return "Copy"
        }()

        return VStack(alignment: .leading, spacing: 8) {
            Button(action: onTapTile) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 4) {
                        Image(systemName: item.type.symbol)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .accessibilityHidden(true)
                        Text(item.type == .code ? (item.codeLanguage?.capitalized ?? "Code") : (item.sourceApp ?? item.type.title))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .lineLimit(1)
                        Spacer(minLength: 2)
                        if item.pinned {
                            Image(systemName: "pin.fill")
                                .font(.caption)
                                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                .accessibilityLabel("Pinned")
                        }
                    }

                    if item.type == .code {
                        Text(item.text)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                            .lineLimit(3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(6)
                            .background(
                                UniSyncTokens.color("code.bg", effectiveScheme),
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                            )
                    } else if item.type == .file {
                        Text(item.fileName ?? item.text)
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(2)
                        if let bytes = item.byteSize, bytes > 0 {
                            let sizeStr = ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
                            Text(overLimit ? "\(sizeStr) · Too large to download" : sizeStr)
                                .font(.system(.caption, design: .monospaced))
                                .foregroundStyle(
                                    overLimit
                                        ? UniSyncTokens.color("status.warning.fg", effectiveScheme)
                                        : UniSyncTokens.color("text.tertiary", effectiveScheme)
                                )
                        }
                    } else {
                        Text(item.text)
                            .font(.footnote)
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(3)
                            .multilineTextAlignment(.leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Spacer(minLength: 0)

            HStack(spacing: 4) {
                Button(action: onSmartAction) {
                    Text(actionLabel)
                        .font(.system(.caption, design: .monospaced).weight(.semibold))
                        .foregroundStyle(
                            overLimit
                                ? UniSyncTokens.color("status.warning.fg", effectiveScheme)
                                : appearance.accent.fg(for: effectiveScheme)
                        )
                        .lineLimit(1)
                        .minimumTouchTarget()
                }
                .buttonStyle(.plain)
                .disabled(isDownloading)

                Spacer(minLength: 2)

                DeliveryReceiptBadge(
                    state: receiptState,
                    entries: receiptEntries,
                    schemeOverride: effectiveScheme,
                    compactLayout: true,
                    onOpenPopover: onInspectReceipt
                )
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, minHeight: 118, alignment: .leading)
        .background(
            isSelected
                ? appearance.accent.color("subtle", for: effectiveScheme)
                : UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isSelected
                        ? appearance.accent.color("border", for: effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: isSelected ? 1.5 : 1
                )
        )
    }
}

struct SharedQueueEntryRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let entry: SharedQueueEntry

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Label(entry.summaryLabel, systemImage: entry.items.first?.kind.symbol ?? "square.and.arrow.down")
                    .font(.subheadline.weight(.medium))
                    .lineLimit(2)
                Spacer()
                statusBadge
            }
            if let peerName = entry.targetPeerName {
                Text("Recipient: \(peerName)")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
            if let error = entry.errorMessage, !error.isEmpty {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
            } else if entry.status == .queued {
                Text("Waiting in the shared queue.")
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
            if entry.status == .failed || entry.status == .queued {
                HStack(spacing: 12) {
                    Button("Retry") { store.retrySharedQueueEntry(entry.id) }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                    Button("Discard", role: .destructive) { store.removeSharedQueueEntry(entry.id) }
                        .buttonStyle(.bordered)
                        .frame(minHeight: 44)
                }
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private var statusBadge: some View {
        switch entry.status {
        case .queued:
            Text("Queued")
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
        case .importing:
            HStack(spacing: 4) {
                ProgressView().controlSize(.mini)
                Text("Importing")
                    .font(.caption.weight(.semibold))
            }
        case .failed:
            Text("Needs attention")
                .font(.caption.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
        }
    }
}

enum PasteCardAttachmentStatus: Equatable {
    case downloading
    case savingOffline
    case keptOffline
    case cached
    case waiting(sourceDevice: String, peerOnline: Bool)
    case onDemand
    case error(String)
}

private struct DropFrames: PreferenceKey {
    static let defaultValue: [ClipDrag.Target: CGRect] = [:]
    static func reduce(value: inout [ClipDrag.Target: CGRect], nextValue: () -> [ClipDrag.Target: CGRect]) {
        value.merge(nextValue(), uniquingKeysWith: { _, next in next })
    }
}

private struct ScrollActivity: ViewModifier {
    let onMotion: (Bool) -> Void
    @GestureState private var dragging = false

    func body(content: Content) -> some View {
        if #available(iOS 18, *) {
            content.onScrollPhaseChange { old, new in
                // Ignore layout changes, finger tracking and programmatic jumps.
                let moving = new == .interacting || new == .decelerating
                if moving || old == .interacting || old == .decelerating { onMotion(moving) }
            }
        } else {
            // Observe the List's pan in global coordinates and retain the vertical
            // direction through drift. GestureState also resets on interruption.
            content.simultaneousGesture(
                DragGesture(minimumDistance: 10, coordinateSpace: .global)
                    .updating($dragging) { motion, active, _ in
                        if abs(motion.translation.height) > abs(motion.translation.width) { active = true }
                    },
                including: .all
            )
            .onChange(of: dragging) { _, active in onMotion(active) }
            .onDisappear { if dragging { onMotion(false) } }
        }
    }
}
