import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

// MARK: - Quick Shelf Root View

struct QuickShelfView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase

    private struct StoreSyncToken: Equatable, Sendable {
        struct ItemStamp: Equatable, Sendable {
            let id: UUID
            let updatedAt: Date
            let pinned: Bool
        }

        struct PeerStamp: Equatable, Sendable {
            let deviceId: String
            let name: String
            let online: Bool
        }

        let nativeState: NativeStoreState
        let items: [ItemStamp]
        let activeOtpIds: [UUID]
        let peers: [PeerStamp]
    }

    @StateObject private var controller: QuickShelfController
    @State private var detailItem: PasteItem?
    @State private var shareItem: PasteItem?
    @State private var showingPreferences = false
    @State private var renamingDevice: ShelfTabDescriptor?
    @State private var renameDraft = ""
    @FocusState private var searchFocused: Bool

    init(controller: QuickShelfController? = nil) {
        _controller = StateObject(
            wrappedValue: controller ?? QuickShelfController { operation, args in
                try await MobileWorkspace.request(operation, args)
            }
        )
    }

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var externalStoreSyncToken: StoreSyncToken {
        StoreSyncToken(
            nativeState: store.nativeState,
            items: store.items.map {
                StoreSyncToken.ItemStamp(id: $0.id, updatedAt: $0.updatedAt, pinned: $0.pinned)
            },
            activeOtpIds: store.activeOtps.map(\.id),
            peers: store.circle.peers.map {
                StoreSyncToken.PeerStamp(deviceId: $0.deviceId, name: $0.name, online: $0.online)
            }
        )
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                if controller.spacesEnabled {
                    spacesVisibilityBar
                }

                searchAndToolsBar

                deviceTabsStrip

                if let error = controller.errorMessage, hasLoadedContent {
                    inlineErrorBanner(error)
                }

                if let deleted = controller.recentlyDeletedClip {
                    undoDeleteBanner(deleted)
                }

                if controller.isSelectionMode || !controller.selectedClipIds.isEmpty {
                    batchSelectionDock
                }

                if shouldShowCrossDeviceEscapeBanner {
                    crossDeviceEscapeRail
                }

                mainContentSection
            }
            .padding(.horizontal, 16)
            .padding(.top, 10)
            .padding(.bottom, 28)
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .refreshable {
            await controller.refreshAll(applyDefaultTab: false)
        }
        .task {
            await controller.loadInitialIfNeeded()
        }
        .onDisappear {
            controller.cancelPendingTasks()
        }
        .onChange(of: controller.noticeMessage) { _, newNotice in
            guard let newNotice, !newNotice.isEmpty else { return }
            store.showToast(newNotice, symbol: "checkmark.circle.fill", kind: .info)
            controller.noticeMessage = nil
        }
        .onChange(of: externalStoreSyncToken) { oldToken, newToken in
            guard oldToken != newToken, newToken.nativeState == .ready else { return }
            if oldToken.nativeState != .ready {
                controller.scheduleExternalRefresh(debounceMilliseconds: 100)
            } else if controller.hasLoaded {
                controller.scheduleExternalRefresh(debounceMilliseconds: 220)
            }
        }
        .onChange(of: scenePhase) { oldPhase, newPhase in
            guard oldPhase != .active, newPhase == .active, store.nativeReady, controller.hasLoaded else { return }
            controller.scheduleExternalRefresh(debounceMilliseconds: 150)
        }
        .sheet(isPresented: $showingPreferences) {
            QuickShelfPreferencesSheet(
                controller: controller,
                onSelectDeviceTab: { deviceId in
                    showingPreferences = false
                    Task { await controller.selectTab(deviceId) }
                },
                onBeginRename: { descriptor in
                    renamingDevice = descriptor
                    renameDraft = descriptor.localAlias ?? descriptor.displayName
                }
            )
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
            .presentationCornerRadius(28)
        }
        .sheet(item: $detailItem) { item in
            PasteDetailSheet(item: item)
                .presentationDetents(item.type == .file || item.type == .image ? [.large] : [.medium, .large])
                .presentationDragIndicator(.visible)
                .presentationCornerRadius(28)
        }
        .sheet(item: $shareItem) { item in
            ClipboardShareView(item: item)
        }
        .alert(
            "Rename Device Tab",
            isPresented: Binding(
                get: { renamingDevice != nil },
                set: { presented in
                    if !presented { renamingDevice = nil }
                }
            ),
            presenting: renamingDevice
        ) { target in
            TextField("Device label", text: $renameDraft)
                .textInputAutocapitalization(.words)
            Button("Save") {
                let targetId = target.deviceId
                let isSelf = target.isSelf
                let draft = renameDraft
                renamingDevice = nil
                Task { await controller.renameDeviceTab(deviceId: targetId, alias: draft, isSelf: isSelf) }
            }
            if target.localAlias != nil && !target.isSelf {
                Button("Reset Name") {
                    let targetId = target.deviceId
                    renamingDevice = nil
                    Task { await controller.renameDeviceTab(deviceId: targetId, alias: nil, isSelf: false) }
                }
            }
            Button("Cancel", role: .cancel) {
                renamingDevice = nil
            }
        } message: { target in
            Text("Set a custom Quick Shelf tab name for \(target.rawDeviceName).")
        }
    }

    private var hasLoadedContent: Bool {
        !controller.visibleClips.isEmpty
            || !controller.visibleTeamItems.isEmpty
            || !controller.visibleDeviceTabs.isEmpty
    }

    private var shouldShowCrossDeviceEscapeBanner: Bool {
        controller.activeTabKind == .personalDevice
            && !controller.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && controller.remoteHitTotal > 0
    }

    // MARK: - Spaces Scope & Visibility Bar

    private var spacesVisibilityBar: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                HStack(spacing: 5) {
                    Image(systemName: controller.workSafe ? "lock.shield.fill" : controller.effectiveSpace.symbol)
                        .font(.caption.weight(.semibold))
                        .accessibilityHidden(true)
                    Text(controller.workSafe ? "Work Safe ON" : "\(controller.effectiveSpace.title) Space")
                        .font(.caption.weight(.semibold))
                }
                .foregroundStyle(spaceAccentColor(for: controller.effectiveSpace))
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(spaceSubtleColor(for: controller.effectiveSpace), in: Capsule())
                .overlay(Capsule().stroke(spaceBorderColor(for: controller.effectiveSpace), lineWidth: 1))

                Spacer(minLength: 4)

                Button {
                    let next = !controller.workSafe
                    Task { await controller.setWorkSafe(next) }
                } label: {
                    Label(
                        controller.workSafe ? "Unlock" : "Work Safe",
                        systemImage: controller.workSafe ? "lock.open" : "lock.fill"
                    )
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(
                        controller.workSafe
                            ? UniSyncTokens.color("signal.amber", effectiveScheme)
                            : UniSyncTokens.color("text.secondary", effectiveScheme)
                    )
                    .padding(.horizontal, 10)
                    .frame(minHeight: 32)
                    .background(
                        controller.workSafe
                            ? UniSyncTokens.color("signal.amberSub", effectiveScheme)
                            : UniSyncTokens.color("surface.overlay", effectiveScheme),
                        in: Capsule()
                    )
                    .overlay(
                        Capsule().stroke(
                            controller.workSafe
                                ? UniSyncTokens.color("signal.amberBdr", effectiveScheme)
                                : UniSyncTokens.color("border.subtle", effectiveScheme),
                            lineWidth: 1
                        )
                    )
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("quickShelf.workSafeToggle")
            }

            HStack(spacing: 6) {
                ForEach(ShelfSpaceScope.allCases) { scope in
                    let isSelected = controller.effectiveSpace == scope
                    let locked = controller.workSafe && scope != .work
                    Button {
                        Task { await controller.setSpaceScope(scope) }
                    } label: {
                        HStack(spacing: 4) {
                            Image(systemName: locked ? "lock.fill" : scope.symbol)
                                .font(.caption2.weight(.semibold))
                                .accessibilityHidden(true)
                            Text(scope.title)
                                .font(.caption.weight(.semibold))
                        }
                        .frame(maxWidth: .infinity, minHeight: 32)
                        .foregroundStyle(
                            isSelected
                                ? spaceOnSolidColor(for: scope)
                                : locked
                                    ? UniSyncTokens.color("text.disabled", effectiveScheme)
                                    : UniSyncTokens.color("text.secondary", effectiveScheme)
                        )
                        .background(
                            isSelected
                                ? spaceAccentColor(for: scope)
                                : UniSyncTokens.color("surface.overlay", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(
                                    isSelected
                                        ? spaceBorderColor(for: scope)
                                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                                    lineWidth: 1
                                )
                        )
                    }
                    .buttonStyle(.plain)
                    .disabled(locked)
                    .accessibilityIdentifier("quickShelf.space.\(scope.rawValue)")
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }

            Text(spacesVisibilitySummary)
                .font(.caption2)
                .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
        }
        .padding(12)
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    controller.workSafe
                        ? UniSyncTokens.color("signal.workBdr", effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: 1
                )
        )
    }

    private var spacesVisibilitySummary: String {
        if controller.workSafe {
            return "Personal clips (including bridged items) and personal-only devices are hidden while Work Safe is active."
        }
        switch controller.effectiveSpace {
        case .work:
            return "Showing Work clips, work/dual devices, and Team member devices."
        case .personal:
            return "Showing Personal clips and personal/dual devices. Team device tabs are hidden; Team Inbox stays isolated."
        case .both:
            return "Showing Personal & Work clips across all eligible Circle and Team devices."
        }
    }

    // MARK: - Search & Tools Bar

    private var searchAndToolsBar: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    .accessibilityHidden(true)

                if let activeDevice = controller.activeDeviceDescriptor {
                    HStack(spacing: 4) {
                        Text(activeDevice.displayName)
                            .font(.caption2.weight(.semibold))
                            .lineLimit(1)
                        Button {
                            Task { await controller.selectTab("all") }
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 9, weight: .bold))
                                .accessibilityHidden(true)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Clear device tab filter")
                    }
                    .foregroundStyle(deviceTintColor(for: activeDevice))
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
                    .overlay(Capsule().stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1))
                }

                TextField(
                    controller.activeDeviceDescriptor != nil ? "Search device or @name…" : "Search shelf or @device…",
                    text: Binding(
                        get: { controller.query },
                        set: { controller.updateSearchQuery($0) }
                    )
                )
                .font(.subheadline)
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.search)
                .focused($searchFocused)
                .onSubmit {
                    Task { await controller.submitSearchImmediately() }
                }
                .accessibilityIdentifier("quickShelf.searchField")

                if !controller.query.isEmpty {
                    Text("\(controller.tabHits)")
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())

                    Button {
                        controller.updateSearchQuery("")
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.subheadline)
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            .frame(minWidth: 30, minHeight: 30)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear search")
                    .accessibilityIdentifier("quickShelf.clearSearch")
                }
            }
            .padding(.horizontal, 10)
            .frame(minHeight: 42)
            .background(
                UniSyncTokens.color("surface.raised", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 11, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .stroke(
                        searchFocused
                            ? appearance.accent.color("border", for: effectiveScheme)
                            : UniSyncTokens.color("border.subtle", effectiveScheme),
                        lineWidth: 1
                    )
            )

            Menu {
                ForEach(ShelfTypeFilter.allCases) { option in
                    Button {
                        Task { await controller.setTypeFilter(option) }
                    } label: {
                        if controller.typeFilter == option {
                            Label(option.title, systemImage: "checkmark")
                        } else {
                            Label(option.title, systemImage: option.symbol)
                        }
                    }
                }
            } label: {
                Image(systemName: controller.typeFilter == .all ? "line.3.horizontal.decrease.circle" : controller.typeFilter.symbol)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(
                        controller.typeFilter == .all
                            ? UniSyncTokens.color("text.secondary", effectiveScheme)
                            : appearance.accent.onSolid(for: effectiveScheme)
                    )
                    .frame(width: 42, height: 42)
                    .background(
                        controller.typeFilter == .all
                            ? UniSyncTokens.color("surface.raised", effectiveScheme)
                            : appearance.accent.solid(for: effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 11, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                            .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                    )
            }
            .accessibilityLabel("Filter by content type: \(controller.typeFilter.title)")
            .accessibilityIdentifier("quickShelf.typeFilter")

            if !controller.isTeamSurfaceActive {
                Button {
                    withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                        if controller.isSelectionMode {
                            controller.clearSelection()
                        } else {
                            controller.isSelectionMode = true
                        }
                    }
                } label: {
                    Image(systemName: controller.isSelectionMode ? "checkmark.circle.fill" : "checkmark.circle")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(
                            controller.isSelectionMode
                                ? appearance.accent.fg(for: effectiveScheme)
                                : UniSyncTokens.color("text.secondary", effectiveScheme)
                        )
                        .frame(width: 42, height: 42)
                        .background(
                            controller.isSelectionMode
                                ? appearance.accent.color("subtle", for: effectiveScheme)
                                : UniSyncTokens.color("surface.raised", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 11, style: .continuous)
                                .stroke(
                                    controller.isSelectionMode
                                        ? appearance.accent.color("border", for: effectiveScheme)
                                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                                    lineWidth: 1
                                )
                        )
                }
                .buttonStyle(.plain)
                .accessibilityLabel(controller.isSelectionMode ? "Exit multi-select" : "Select clips")
                .accessibilityIdentifier("quickShelf.selectMode")
            }

            Button {
                showingPreferences = true
            } label: {
                ZStack(alignment: .topTrailing) {
                    Image(systemName: "slider.horizontal.3")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .frame(width: 42, height: 42)
                        .background(
                            UniSyncTokens.color("surface.raised", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 11, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 11, style: .continuous)
                                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                        )

                    if controller.overflowDeviceCount > 0 {
                        Text("+\(controller.overflowDeviceCount)")
                            .font(.system(size: 9, weight: .bold).monospacedDigit())
                            .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                            .padding(.horizontal, 4)
                            .padding(.vertical, 1)
                            .background(appearance.accent.solid(for: effectiveScheme), in: Capsule())
                            .offset(x: 4, y: -4)
                    }
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Tab preferences and more devices")
            .accessibilityIdentifier("quickShelf.preferencesButton")
        }
    }

    // MARK: - Device Tabs Strip

    private var deviceTabsStrip: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    utilityTabButton(
                        id: "all",
                        title: "All",
                        symbol: "square.stack.3d.up.fill",
                        count: controller.allTabBadgeCount,
                        isTeamStyle: false
                    )

                    ForEach(controller.visibleDeviceTabs) { tab in
                        deviceTabChip(tab)
                    }

                    utilityTabButton(
                        id: "pinned",
                        title: "Pinned",
                        symbol: "pin.fill",
                        count: controller.pinnedTabBadgeCount,
                        isTeamStyle: false
                    )

                    if controller.showTeamTab {
                        utilityTabButton(
                            id: "team",
                            title: "Team Inbox",
                            symbol: "diamond.fill",
                            count: controller.teamTabBadgeCount,
                            isTeamStyle: true
                        )
                    }

                    if controller.overflowDeviceCount > 0 {
                        Button {
                            showingPreferences = true
                        } label: {
                            HStack(spacing: 4) {
                                Text("+\(controller.overflowDeviceCount)")
                                    .font(.caption.weight(.bold).monospacedDigit())
                                Image(systemName: "chevron.down")
                                    .font(.caption2.weight(.semibold))
                                    .accessibilityHidden(true)
                            }
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .padding(.horizontal, 11)
                            .frame(minHeight: 34)
                            .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: Capsule())
                            .overlay(Capsule().stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                            .frame(minHeight: 44)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("\(controller.overflowDeviceCount) more devices")
                        .accessibilityIdentifier("quickShelf.overflowButton")
                    }
                }
                .padding(.vertical, 2)
            }
            .onChange(of: controller.activeTab) { _, nextTab in
                withAnimation(reduceMotion ? nil : .easeInOut(duration: USMotion.normalDuration)) {
                    proxy.scrollTo(nextTab, anchor: .center)
                }
            }
        }
    }

    private func utilityTabButton(
        id: String,
        title: String,
        symbol: String,
        count: Int,
        isTeamStyle: Bool
    ) -> some View {
        let isSelected = controller.activeTab == id
        let selectedBg = isTeamStyle
            ? UniSyncTokens.color("signal.team", effectiveScheme)
            : appearance.accent.solid(for: effectiveScheme)
        let selectedFg = isTeamStyle
            ? UniSyncTokens.color("signal.teamInk", effectiveScheme)
            : appearance.accent.onSolid(for: effectiveScheme)
        let idleBorder = isTeamStyle
            ? UniSyncTokens.color("signal.teamBdr", effectiveScheme)
            : UniSyncTokens.color("border.subtle", effectiveScheme)

        return Button {
            Task { await controller.selectTab(id) }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: symbol)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(
                        isSelected
                            ? selectedFg
                            : isTeamStyle
                                ? UniSyncTokens.color("signal.team", effectiveScheme)
                                : UniSyncTokens.color("text.secondary", effectiveScheme)
                    )
                    .accessibilityHidden(true)

                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)

                if count > 0 {
                    Text("\(count)")
                        .font(.caption2.weight(.bold).monospacedDigit())
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(
                            isSelected
                                ? selectedFg.opacity(0.22)
                                : isTeamStyle
                                    ? UniSyncTokens.color("signal.teamSub", effectiveScheme)
                                    : UniSyncTokens.color("surface.overlay", effectiveScheme),
                            in: Capsule()
                        )
                }
            }
            .foregroundStyle(isSelected ? selectedFg : UniSyncTokens.color("text.primary", effectiveScheme))
            .padding(.horizontal, 12)
            .frame(minHeight: 34)
            .background(
                isSelected ? selectedBg : UniSyncTokens.color("surface.raised", effectiveScheme),
                in: Capsule()
            )
            .overlay(Capsule().stroke(isSelected ? selectedBg : idleBorder, lineWidth: 1))
            .frame(minHeight: 44)
        }
        .buttonStyle(.plain)
        .id(id)
        .accessibilityIdentifier("quickShelf.tab.\(id)")
        .accessibilityLabel("\(title), \(count) items")
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private func deviceTabChip(_ tab: ShelfTabDescriptor) -> some View {
        let isSelected = controller.activeTab.caseInsensitiveCompare(tab.deviceId) == .orderedSame
        let tint = deviceTintColor(for: tab)
        let count = controller.hitCount(forDeviceId: tab.deviceId)

        return Button {
            Task { await controller.selectTab(tab.deviceId) }
        } label: {
            HStack(spacing: 6) {
                ZStack(alignment: .bottomTrailing) {
                    Image(systemName: tab.platformSymbol)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(isSelected ? appearance.accent.onSolid(for: effectiveScheme) : tint)
                        .opacity(tab.online ? 1.0 : 0.55)
                        .accessibilityHidden(true)

                    Circle()
                        .fill(
                            tab.online
                                ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                : UniSyncTokens.color("text.disabled", effectiveScheme)
                        )
                        .frame(width: 6, height: 6)
                        .overlay(
                            Circle().stroke(
                                isSelected
                                    ? appearance.accent.solid(for: effectiveScheme)
                                    : UniSyncTokens.color("surface.raised", effectiveScheme),
                                lineWidth: 1.2
                            )
                        )
                        .offset(x: 3, y: 2)
                }

                if tab.isTeam, let monogram = tab.teamMonogram {
                    Text(monogram)
                        .font(.system(size: 9, weight: .bold, design: .monospaced))
                        .foregroundStyle(
                            isSelected
                                ? appearance.accent.onSolid(for: effectiveScheme)
                                : UniSyncTokens.color("signal.team", effectiveScheme)
                        )
                        .padding(.horizontal, 4)
                        .padding(.vertical, 1)
                        .background(
                            isSelected
                                ? appearance.accent.onSolid(for: effectiveScheme).opacity(0.2)
                                : UniSyncTokens.color("signal.teamSub", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 4, style: .continuous)
                        )
                }

                Text(tab.displayName)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)

                if tab.hasActiveOtp {
                    Circle()
                        .fill(UniSyncTokens.color("signal.amber", effectiveScheme))
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                }

                if tab.isPinnedTab {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(
                            isSelected
                                ? appearance.accent.onSolid(for: effectiveScheme).opacity(0.85)
                                : UniSyncTokens.color("text.tertiary", effectiveScheme)
                        )
                        .accessibilityHidden(true)
                }

                if count > 0 || !controller.query.isEmpty {
                    Text("\(count)")
                        .font(.caption2.weight(.bold).monospacedDigit())
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(
                            isSelected
                                ? appearance.accent.onSolid(for: effectiveScheme).opacity(0.22)
                                : UniSyncTokens.color("surface.overlay", effectiveScheme),
                            in: Capsule()
                        )
                }
            }
            .foregroundStyle(
                isSelected
                    ? appearance.accent.onSolid(for: effectiveScheme)
                    : UniSyncTokens.color("text.primary", effectiveScheme)
            )
            .padding(.horizontal, 12)
            .frame(minHeight: 34)
            .background(
                isSelected
                    ? appearance.accent.solid(for: effectiveScheme)
                    : UniSyncTokens.color("surface.raised", effectiveScheme),
                in: Capsule()
            )
            .overlay(
                Capsule().stroke(
                    isSelected
                        ? appearance.accent.solid(for: effectiveScheme)
                        : tab.isTeam
                            ? UniSyncTokens.color("signal.teamBdr", effectiveScheme)
                            : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: 1
                )
            )
            .frame(minHeight: 44)
        }
        .buttonStyle(.plain)
        .id(tab.deviceId)
        .contextMenu {
            deviceTabContextMenu(tab)
        }
        .accessibilityIdentifier("quickShelf.deviceTab.\(tab.deviceId)")
        .accessibilityLabel(deviceTabAccessibilityLabel(tab, count: count))
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }

    private func deviceTabAccessibilityLabel(_ tab: ShelfTabDescriptor, count: Int) -> String {
        var parts = [tab.displayName]
        if tab.isSelf { parts.append("this device") }
        if tab.isTeam, let teamName = tab.teamName { parts.append("team \(teamName)") }
        parts.append(tab.online ? "online" : "offline")
        parts.append("\(count) items")
        return parts.joined(separator: ", ")
    }

    @ViewBuilder
    private func deviceTabContextMenu(_ tab: ShelfTabDescriptor) -> some View {
        Button {
            Task { await controller.togglePinDeviceTab(deviceId: tab.deviceId, currentlyPinned: tab.isPinnedTab) }
        } label: {
            Label(tab.isPinnedTab ? "Unpin Tab" : "Pin Tab", systemImage: tab.isPinnedTab ? "pin.slash" : "pin")
        }

        Button {
            renamingDevice = tab
            renameDraft = tab.localAlias ?? tab.displayName
        } label: {
            Label("Rename Tab…", systemImage: "pencil")
        }

        Button {
            Task { await controller.setDefaultTab(tab.deviceId) }
        } label: {
            Label("Set as Default Tab", systemImage: "star")
        }

        Menu("Hardware Tint") {
            ForEach(0..<8, id: \.self) { slot in
                Button {
                    Task { await controller.setDeviceTint(deviceId: tab.deviceId, colorSlot: slot) }
                } label: {
                    Label(
                        deviceTintName(slot),
                        systemImage: tab.normalizedColorSlot == slot ? "checkmark.circle.fill" : "circle.fill"
                    )
                }
            }
        }

        if controller.spacesEnabled && !tab.isTeam {
            Menu("Device Space Role") {
                ForEach(ShelfDeviceSpaceRole.allCases) { role in
                    Button {
                        Task { await controller.setDeviceSpaceRole(deviceId: tab.deviceId, role: role) }
                    } label: {
                        Label(
                            role.title,
                            systemImage: tab.spaceRole == role ? "checkmark" : "circle"
                        )
                    }
                }
            }
        }

        Divider()

        Button(role: .destructive) {
            Task { await controller.setDeviceTabHidden(deviceId: tab.deviceId, hidden: true) }
        } label: {
            Label("Hide Tab", systemImage: "eye.slash")
        }

        Button {
            Task { await controller.resetPreferences(deviceId: tab.deviceId) }
        } label: {
            Label("Reset Tab Preferences", systemImage: "arrow.counterclockwise")
        }
    }

    // MARK: - Cross-Device Search Escape Rail

    private var crossDeviceEscapeRail: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass.circle.fill")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 2) {
                    Text("Found \(controller.remoteHitTotal) match\(controller.remoteHitTotal == 1 ? "" : "es") on other devices")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    Text(
                        controller.remoteHits
                            .prefix(3)
                            .map { "\($0.deviceName) (\($0.hitCount))" }
                            .joined(separator: " · ")
                    )
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .lineLimit(2)
                }

                Spacer(minLength: 4)

                Button("Search All") {
                    Task { await controller.selectTab("all") }
                }
                .font(.caption.weight(.semibold))
                .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(appearance.accent.solid(for: effectiveScheme), in: Capsule())
                .buttonStyle(.plain)
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(controller.remoteHits.prefix(5)) { hit in
                        Button {
                            Task { await controller.selectTab(hit.deviceId) }
                        } label: {
                            HStack(spacing: 4) {
                                Text(hit.deviceName)
                                    .font(.caption2.weight(.semibold))
                                Text("\(hit.hitCount)")
                                    .font(.caption2.weight(.bold).monospacedDigit())
                                    .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                            }
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 5)
                            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
                            .overlay(Capsule().stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .padding(12)
        .background(
            appearance.accent.color("subtle", for: effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1)
        )
    }

    // MARK: - Inline Banners & Batch Dock

    private func inlineErrorBanner(_ message: String) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                .accessibilityHidden(true)
            Text(message)
                .font(.footnote)
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Retry") {
                Task { await controller.refreshAll(applyDefaultTab: false) }
            }
            .font(.footnote.weight(.semibold))
            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
        }
        .padding(12)
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(UniSyncTokens.color("signal.roseBdr", effectiveScheme), lineWidth: 1)
        )
    }

    private func undoDeleteBanner(_ clip: ShelfClip) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "trash.slash")
                .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                .accessibilityHidden(true)
            Text("Removed clip · Undo available")
                .font(.footnote.weight(.medium))
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
            Spacer()
            Button("Undo") {
                Task {
                    _ = await controller.performClipAction(.restore, itemId: clip.id)
                    store.refresh()
                }
            }
            .font(.footnote.weight(.semibold))
            .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
            Button {
                controller.dismissUndoBanner()
            } label: {
                Image(systemName: "xmark")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss undo banner")
        }
        .padding(12)
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1)
        )
    }

    private var batchSelectionDock: some View {
        let selectedClips = controller.selectedClipIds.compactMap { id in
            controller.visibleClips.first { $0.id == id }
        }
        let allPinned = !selectedClips.isEmpty && selectedClips.allSatisfy(\.isPinned)
        let deviceCount = Set(selectedClips.map(\.originDeviceId)).count

        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(
                    controller.selectedClipIds.isEmpty
                        ? "Tap clips to select"
                        : "\(controller.selectedClipIds.count) selected · \(deviceCount) device\(deviceCount == 1 ? "" : "s")"
                )
                .font(.footnote.weight(.semibold))
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))

                Spacer()

                Button("Done") {
                    controller.clearSelection()
                }
                .font(.footnote.weight(.semibold))
                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
            }

            if !controller.selectedClipIds.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        Button {
                            let ids = controller.selectedClipIds
                            Task {
                                _ = await controller.setBatchPin(itemIds: ids, pinned: !allPinned)
                                store.refresh()
                            }
                        } label: {
                            Label(allPinned ? "Unpin" : "Pin", systemImage: allPinned ? "pin.slash" : "pin")
                                .font(.caption.weight(.semibold))
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))

                        if controller.spacesEnabled {
                            Button {
                                let ids = controller.selectedClipIds
                                Task {
                                    _ = await controller.performClipAction(.moveSpace, itemIds: ids, spaceId: .work)
                                    controller.clearSelection()
                                    store.refresh()
                                }
                            } label: {
                                Label("Move to Work", systemImage: "briefcase.fill")
                                    .font(.caption.weight(.semibold))
                            }
                            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))

                            if !controller.workSafe {
                                Button {
                                    let ids = controller.selectedClipIds
                                    Task {
                                        _ = await controller.performClipAction(.moveSpace, itemIds: ids, spaceId: .personal)
                                        controller.clearSelection()
                                        store.refresh()
                                    }
                                } label: {
                                    Label("Move to Personal", systemImage: "person.fill")
                                        .font(.caption.weight(.semibold))
                                }
                                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                            }
                        }

                        Button(role: .destructive) {
                            let ids = controller.selectedClipIds
                            Task {
                                _ = await controller.performClipAction(.delete, itemIds: ids)
                                controller.clearSelection()
                                store.refresh()
                            }
                        } label: {
                            Label("Delete", systemImage: "trash")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                    }
                }
            }
        }
        .padding(12)
        .background(
            appearance.accent.color("subtle", for: effectiveScheme),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1)
        )
    }

    // MARK: - Main Content Area

    @ViewBuilder
    private var mainContentSection: some View {
        if controller.isLoading && !hasLoadedContent {
            loadingStateView
        } else if let error = controller.errorMessage, !hasLoadedContent {
            errorStateView(error)
        } else if controller.isTeamSurfaceActive {
            teamInboxContent
        } else {
            personalClipsContent
        }
    }

    private var loadingStateView: some View {
        VStack(spacing: 14) {
            ProgressView()
                .controlSize(.regular)
            Text("Loading Quick Shelf…")
                .font(.subheadline.weight(.medium))
                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 48)
    }

    private func errorStateView(_ message: String) -> some View {
        SectionCard {
            VStack(spacing: 12) {
                Image(systemName: "wifi.exclamationmark")
                    .font(.title2)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    .accessibilityHidden(true)
                Text("Quick Shelf Unavailable")
                    .font(.headline)
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                Text(message)
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .multilineTextAlignment(.center)
                Button("Retry") {
                    Task { await controller.refreshAll(applyDefaultTab: true) }
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 12)
        }
    }

    @ViewBuilder
    private var personalClipsContent: some View {
        if controller.visibleClips.isEmpty {
            emptyPersonalStateView
        } else {
            shelfStatusSummaryRow

            ForEach(controller.visibleClips) { clip in
                if clip.isOtp && !controller.isSelectionMode {
                    shelfOtpCard(clip)
                } else {
                    shelfClipCard(clip)
                }
            }

            if controller.hasMore {
                Button {
                    Task { await controller.loadMore() }
                } label: {
                    HStack(spacing: 8) {
                        if controller.isLoadingMore {
                            ProgressView().controlSize(.small)
                        }
                        Text(controller.isLoadingMore ? "Loading more…" : "Load More Clips")
                    }
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(controller.isLoadingMore)
                .padding(.top, 4)
            }
        }
    }

    private var shelfStatusSummaryRow: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(
                    controller.onlineDeviceCount > 0
                        ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                        : UniSyncTokens.color("text.disabled", effectiveScheme)
                )
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)

            Text(
                "\(controller.onlineDeviceCount)/\(max(1, controller.visibleDeviceTabs.count)) online · \(controller.tabHits) clip\(controller.tabHits == 1 ? "" : "s")"
            )
            .font(.caption.monospacedDigit())
            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))

            Spacer()

            if controller.isRefreshing {
                ProgressView()
                    .controlSize(.mini)
            }
        }
        .padding(.horizontal, 4)
    }

    private var emptyPersonalStateView: some View {
        ContentUnavailableView {
            Label(emptyPersonalTitle, systemImage: emptyPersonalSymbol)
        } description: {
            Text(emptyPersonalDescription)
        } actions: {
            if shouldShowCrossDeviceEscapeBanner {
                Button("Search All (\(controller.remoteHitTotal))") {
                    Task { await controller.selectTab("all") }
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
            } else if !controller.query.isEmpty || controller.typeFilter != .all {
                Button("Reset Filters") {
                    Task { await controller.clearSearchAndFilters() }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            } else if controller.activeTab != "all" {
                Button("Show All Devices") {
                    Task { await controller.selectTab("all") }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            }
        }
        .padding(.top, 24)
    }

    private var emptyPersonalTitle: String {
        if let active = controller.activeDeviceDescriptor {
            return controller.query.isEmpty ? "No clips from \(active.displayName)" : "No matches in \(active.displayName)"
        }
        if controller.activeTab == "pinned" { return "No pinned clips" }
        if !controller.query.isEmpty { return "No matching clips" }
        if controller.typeFilter != .all { return "No \(controller.typeFilter.title.lowercased())" }
        if controller.workSafe { return "No Work Space clips" }
        return "Quick Shelf is empty"
    }

    private var emptyPersonalSymbol: String {
        if controller.activeTab == "pinned" { return "pin.slash" }
        if !controller.query.isEmpty { return "magnifyingglass" }
        if controller.typeFilter != .all { return controller.typeFilter.symbol }
        return "square.stack.3d.up"
    }

    private var emptyPersonalDescription: String {
        if shouldShowCrossDeviceEscapeBanner {
            return "Matches were found on other devices in your Circle."
        }
        if controller.workSafe {
            return "Work Safe is active. Personal clips, including bridged items, remain hidden until unlocked."
        }
        if !controller.query.isEmpty || controller.typeFilter != .all {
            return "Try another search term, clear the content filter, or switch device tabs."
        }
        return "Copied items across your paired devices will appear here automatically."
    }

    // MARK: - Active OTP Card (CD-14 Promoted)

    @ViewBuilder
    private func shelfOtpCard(_ clip: ShelfClip) -> some View {
        let pasteItem = resolvedPasteItem(for: clip)
        if let otp = clip.otpInfo {
            TimelineView(.periodic(from: .now, by: 1)) { context in
                let masked = store.isOtpMasked(pasteItem)
                let remaining = pasteItem.remainingOtpSeconds(at: context.date)
                let countdown = pasteItem.formattedOtpCountdown(at: context.date) ?? "5:00"
                let expiringSoon = (remaining ?? 300) <= 60

                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Image(systemName: "key.fill")
                            .font(.caption.weight(.bold))
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                            .accessibilityHidden(true)

                        Text(otp.displayServiceName)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(1)

                        UniSyncPill(text: otp.channel.title, symbol: otp.channel.symbol, variant: .accent)

                        if controller.spacesEnabled {
                            spaceBadge(clip.spaceId, isBridged: clip.isActivelyBridged())
                        }

                        Spacer(minLength: 4)

                        HStack(spacing: 4) {
                            Image(systemName: "timer")
                                .font(.caption2.weight(.semibold))
                                .accessibilityHidden(true)
                            Text(countdown)
                                .font(.caption.weight(.semibold).monospacedDigit())
                        }
                        .foregroundStyle(
                            expiringSoon
                                ? UniSyncTokens.color("status.warning.fg", effectiveScheme)
                                : UniSyncTokens.color("status.success.fg", effectiveScheme)
                        )
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(
                            expiringSoon
                                ? UniSyncTokens.color("e2ee.attention.bg", effectiveScheme)
                                : UniSyncTokens.color("e2ee.online.bg", effectiveScheme),
                            in: Capsule()
                        )
                    }

                    HStack(spacing: 10) {
                        Text(masked ? otp.maskedDisplayCode : otp.formattedDisplayCode)
                            .font(.system(.title2, design: .monospaced).weight(.bold))
                            .tracking(2)
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))

                        Spacer()

                        Button {
                            store.toggleRevealOtp(pasteItem)
                        } label: {
                            Image(systemName: masked ? "eye" : "eye.slash")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .frame(minWidth: 40, minHeight: 40)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(masked ? "Reveal code" : "Mask code")
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(
                        UniSyncTokens.color("code.bg", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )

                    HStack(spacing: 8) {
                        Button {
                            performCopy(clip, mode: .default, burnOtp: true)
                        } label: {
                            Label("Auto-Fill & Burn", systemImage: "bolt.fill")
                                .font(.footnote.weight(.semibold))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))

                        Button {
                            performCopy(clip, mode: .default, burnOtp: false)
                        } label: {
                            Image(systemName: "doc.on.doc")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .frame(width: 44, height: 44)
                                .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Copy verification code")

                        Button {
                            Task {
                                _ = await controller.performClipAction(.burnOtp, itemId: clip.id)
                                store.refresh()
                            }
                        } label: {
                            Image(systemName: "flame.fill")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                                .frame(width: 44, height: 44)
                                .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Burn code")
                    }

                    HStack(spacing: 6) {
                        Text(clip.originDeviceName)
                        Text("·")
                        Text("Slot 1 Auto-Pin")
                        Spacer()
                        Button("Not an OTP") {
                            Task {
                                _ = await controller.performClipAction(.dismissOtp, itemId: clip.id, suppressSender: true)
                                store.refresh()
                            }
                        }
                        .font(.caption.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .buttonStyle(.plain)
                    }
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }
                .padding(14)
                .background(
                    UniSyncTokens.color("surface.raised", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1.5)
                )
            }
        }
    }

    // MARK: - Personal Clip Card

    private func shelfClipCard(_ clip: ShelfClip) -> some View {
        let pasteItem = resolvedPasteItem(for: clip)
        let originDev = controller.deviceById[clip.originDeviceId.lowercased()]
        let originOnline = originDev?.online ?? true
        let tint = originDev.map(deviceTintColor(for:))
            ?? UniSyncTokens.color("deviceTint.slot\(ShelfPlatformSymbol.deterministicColorSlot(for: clip.originDeviceId))", effectiveScheme)
        let selectionIdx = controller.selectedClipIds.firstIndex(of: clip.id)
        let isSelected = selectionIdx != nil
        let showHairline = !controller.isDeviceTab

        return VStack(alignment: .leading, spacing: 0) {
            if showHairline {
                Rectangle()
                    .fill(tint)
                    .frame(height: 3)
            }

            VStack(alignment: .leading, spacing: 10) {
                // Header
                HStack(spacing: 6) {
                    if controller.isSelectionMode {
                        selectionBadge(index: selectionIdx)
                    } else {
                        Circle()
                            .fill(contentDotColor(for: clip))
                            .frame(width: 7, height: 7)
                            .accessibilityHidden(true)
                    }

                    Text(clip.typeDisplayLabel)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .lineLimit(1)

                    if controller.spacesEnabled {
                        spaceBadge(clip.spaceId, isBridged: clip.isActivelyBridged())
                    }

                    if clip.keptOffline {
                        Image(systemName: "arrow.down.to.line.circle.fill")
                            .font(.caption2)
                            .foregroundStyle(UniSyncTokens.color("status.success.fg", effectiveScheme))
                            .accessibilityLabel("Kept offline")
                    }

                    Spacer(minLength: 4)

                    if !controller.isSelectionMode {
                        Button {
                            Task {
                                _ = await controller.toggleClipPin(clip)
                                store.refresh()
                            }
                        } label: {
                            Image(systemName: clip.isPinned ? "pin.fill" : "pin")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(
                                    clip.isPinned
                                        ? UniSyncTokens.color("signal.amber", effectiveScheme)
                                        : UniSyncTokens.color("text.tertiary", effectiveScheme)
                                )
                                .frame(width: 32, height: 32)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(clip.isPinned ? "Unpin clip" : "Pin clip")

                        Button {
                            performCopy(clip, mode: .default)
                        } label: {
                            Label("Copy", systemImage: "doc.on.doc")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                .padding(.horizontal, 9)
                                .padding(.vertical, 5)
                                .background(appearance.accent.color("subtle", for: effectiveScheme), in: Capsule())
                                .overlay(Capsule().stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Copy \(clip.typeDisplayLabel)")
                    }
                }

                // Body
                clipCardBody(clip, originOnline: originOnline)

                // Smart Actions Strip
                if !controller.isSelectionMode {
                    clipSmartActionsRow(clip, pasteItem: pasteItem, originOnline: originOnline)
                }

                if !clip.detectedEntities.isEmpty && !controller.isSelectionMode {
                    DetectedEntityActionsBar(
                        entities: clip.detectedEntities,
                        onCopy: { value, toast in
                            store.writeLocalText(value, toastMessage: toast, promoteItemID: pasteItem.id)
                        }
                    )
                }

                // Footer
                HStack(spacing: 6) {
                    Image(systemName: originDev?.platformSymbol ?? "laptopcomputer")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(tint)
                        .opacity(originOnline ? 1.0 : 0.5)
                        .accessibilityHidden(true)

                    Circle()
                        .fill(
                            originOnline
                                ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                : UniSyncTokens.color("text.disabled", effectiveScheme)
                        )
                        .frame(width: 5, height: 5)
                        .accessibilityHidden(true)

                    Text(originDev?.displayName ?? clip.originDeviceName)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .lineLimit(1)

                    if let app = clip.sourceAppName, !app.isEmpty {
                        Text("· \(app)")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                            .lineLimit(1)
                    }

                    Spacer(minLength: 4)

                    Text(clip.updatedAt, style: .relative)
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        .lineLimit(1)

                    DeliveryReceiptBadge(
                        state: store.deliveryReceiptState(for: pasteItem),
                        entries: store.peerReceiptBreakdown(for: pasteItem),
                        schemeOverride: effectiveScheme,
                        compactLayout: true,
                        onOpenPopover: { store.refreshDeliveryStatus(for: pasteItem.id) }
                    )
                }
            }
            .padding(13)
        }
        .background(
            isSelected
                ? appearance.accent.color("subtle", for: effectiveScheme)
                : UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 13, style: .continuous)
        )
        .clipShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 13, style: .continuous)
                .stroke(
                    isSelected
                        ? appearance.accent.color("border", for: effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: isSelected ? 1.5 : 1
                )
        )
        .contentShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
        .onTapGesture {
            if controller.isSelectionMode {
                controller.toggleSelection(clipId: clip.id)
            } else {
                detailItem = pasteItem
            }
        }
        .contextMenu {
            clipContextMenu(clip, pasteItem: pasteItem, originOnline: originOnline)
        }
    }

    private func selectionBadge(index: Int?) -> some View {
        ZStack {
            Circle()
                .fill(
                    index != nil
                        ? appearance.accent.solid(for: effectiveScheme)
                        : UniSyncTokens.color("surface.overlay", effectiveScheme)
                )
                .frame(width: 22, height: 22)
                .overlay(
                    Circle().stroke(
                        index != nil
                            ? appearance.accent.solid(for: effectiveScheme)
                            : UniSyncTokens.color("border.default", effectiveScheme),
                        lineWidth: 1
                    )
                )
            if let index {
                Text("\(index + 1)")
                    .font(.caption2.weight(.bold).monospacedDigit())
                    .foregroundStyle(appearance.accent.onSolid(for: effectiveScheme))
            }
        }
    }

    @ViewBuilder
    private func clipCardBody(_ clip: ShelfClip, originOnline: Bool) -> some View {
        switch clip.primaryType {
        case "Image":
            VStack(alignment: .leading, spacing: 6) {
                #if canImport(UIKit)
                if let data = clip.thumbnailData, let uiImage = UIImage(data: data) {
                    ZStack(alignment: .bottomTrailing) {
                        Image(uiImage: uiImage)
                            .resizable()
                            .scaledToFill()
                            .frame(maxWidth: .infinity)
                            .frame(height: 136)
                            .clipped()
                            .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 9, style: .continuous)
                                    .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                            )
                        if let ocr = clip.ocrText, !ocr.isEmpty {
                            Text("OCR")
                                .font(.system(size: 9, weight: .bold, design: .monospaced))
                                .foregroundStyle(UniSyncTokens.color("signal.iris", effectiveScheme))
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Color.black.opacity(0.75), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                                .padding(6)
                        }
                    }
                } else {
                    HStack(spacing: 8) {
                        Image(systemName: "photo")
                            .foregroundStyle(UniSyncTokens.color("contentType.image", effectiveScheme))
                            .accessibilityHidden(true)
                        Text(clip.blobCachedLocally ? "Image preview ready in Details" : "Available on demand")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(UniSyncTokens.color("surface.recess", effectiveScheme), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                }
                #endif

                HStack(spacing: 6) {
                    Text(clip.fileName ?? "Screenshot")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(1)
                    Spacer()
                    if let w = clip.imageWidth, let h = clip.imageHeight, w > 0, h > 0 {
                        Text("\(w)×\(h)")
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                    if clip.totalSizeBytes > 0 {
                        Text(formatByteSize(clip.totalSizeBytes))
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                }
            }

        case "Color":
            if let parsed = clip.parsedColor {
                let isLightSwatch = parsed.contrastRatio(againstWhite: false) > 4.5
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(parsed.hex)
                            .font(.system(.headline, design: .monospaced).weight(.bold))
                        Spacer()
                        Text("\(Int((parsed.alpha * 100).rounded()))%")
                            .font(.caption2.weight(.bold).monospacedDigit())
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.white.opacity(0.24), in: Capsule())
                    }
                    .foregroundStyle(isLightSwatch ? Color(hex: "#0A0C10") : Color(hex: "#F3F5FA"))
                    .padding(.horizontal, 12)
                    .frame(height: 48)
                    .background(parsed.color, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                            .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                    )

                    Text("\(parsed.rgb) · \(parsed.oklch)")
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .lineLimit(1)
                }
            } else {
                Text(clip.previewText)
                    .font(.system(.subheadline, design: .monospaced))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(2)
            }

        case "File":
            let ext = clip.fileName?.split(separator: ".").last.map { String($0).uppercased().prefix(5) } ?? "FILE"
            HStack(spacing: 10) {
                Text(String(ext))
                    .font(.system(.caption2, design: .monospaced).weight(.bold))
                    .foregroundStyle(UniSyncTokens.color("signal.rose", effectiveScheme))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 10)
                    .background(UniSyncTokens.color("signal.roseSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("signal.roseBdr", effectiveScheme), lineWidth: 1)
                    )

                VStack(alignment: .leading, spacing: 3) {
                    Text(clip.fileName ?? clip.previewText)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(1)
                    HStack(spacing: 6) {
                        Text(formatByteSize(clip.totalSizeBytes))
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        Text("·")
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        Text(
                            !clip.blobCachedLocally && !originOnline
                                ? "Needs \(clip.originDeviceName) online"
                                : !clip.blobCachedLocally
                                    ? "On demand"
                                    : "Cached locally"
                        )
                        .font(.caption)
                        .foregroundStyle(
                            clip.blobCachedLocally
                                ? UniSyncTokens.color("status.success.fg", effectiveScheme)
                                : UniSyncTokens.color("status.warning.fg", effectiveScheme)
                        )
                        .lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(10)
            .background(UniSyncTokens.color("surface.recess", effectiveScheme), in: RoundedRectangle(cornerRadius: 9, style: .continuous))

        case "Url":
            VStack(alignment: .leading, spacing: 4) {
                if let title = clip.urlTitle, !title.isEmpty {
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(2)
                }
                Text(clip.previewText)
                    .font(.system(.footnote, design: .monospaced))
                    .foregroundStyle(UniSyncTokens.color("contentType.url", effectiveScheme))
                    .lineLimit(2)
                    .truncationMode(.middle)
                if UniSyncURLCleaner.hasTrackingParameters(clip.previewText) {
                    UniSyncPill(text: "Tracking params removable", symbol: "sparkles", variant: .accent)
                }
            }

        default:
            if clip.isCodeSnippet {
                Text(clip.previewText)
                    .font(.system(.footnote, design: .monospaced))
                    .foregroundStyle(UniSyncTokens.color("code.fg", effectiveScheme))
                    .lineLimit(4)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(UniSyncTokens.color("code.bg", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
            } else {
                Text(clip.previewText)
                    .font(.subheadline)
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .lineLimit(4)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    @ViewBuilder
    private func clipSmartActionsRow(_ clip: ShelfClip, pasteItem: PasteItem, originOnline: Bool) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                if clip.primaryType == "Url" {
                    if UniSyncURLCleaner.hasTrackingParameters(clip.previewText) {
                        smartActionChip("Clean URL", symbol: "sparkles") {
                            performCopy(clip, mode: .cleanUrl)
                        }
                    }
                    if let url = URL(string: UniSyncURLCleaner.cleanURLString(from: clip.previewText) ?? clip.previewText.trimmingCharacters(in: .whitespacesAndNewlines)) {
                        smartActionChip("Open", symbol: "safari") {
                            openURL(url)
                        }
                    }
                    smartActionChip("Markdown", symbol: "link") {
                        performCopy(clip, mode: .markdownLink)
                    }
                } else if clip.primaryType == "Color" {
                    smartActionChip("HEX", symbol: "eyedropper") {
                        performCopy(clip, mode: .colorHex)
                    }
                    smartActionChip("OKLCH", symbol: "paintpalette") {
                        performCopy(clip, mode: .colorOklch)
                    }
                    smartActionChip("RGB", symbol: "slider.horizontal.below.rectangle") {
                        performCopy(clip, mode: .colorRgb)
                    }
                    smartActionChip("CSS Var", symbol: "chevron.left.forwardslash.chevron.right") {
                        performCopy(clip, mode: .colorCss)
                    }
                } else if clip.isCodeSnippet {
                    smartActionChip("Code Fence", symbol: "doc.plaintext") {
                        performCopy(clip, mode: .codeFence)
                    }
                    smartActionChip("Plain Text", symbol: "text.alignleft") {
                        performCopy(clip, mode: .plain)
                    }
                } else if clip.primaryType == "Image" {
                    if let ocr = clip.ocrText, !ocr.isEmpty {
                        smartActionChip("Copy OCR", symbol: "text.viewfinder") {
                            performCopy(clip, mode: .ocr)
                        }
                    } else {
                        smartActionChip("Extract OCR", symbol: "text.viewfinder") {
                            store.extractImageOcrInBackground(pasteItem)
                        }
                    }
                    if !clip.keptOffline {
                        smartActionChip("Keep Offline", symbol: "arrow.down.to.line.circle") {
                            Task {
                                _ = await controller.performClipAction(.keepOffline, itemId: clip.id)
                                store.refresh()
                            }
                        }
                    }
                } else if clip.primaryType == "File" {
                    if !clip.blobCachedLocally {
                        smartActionChip(originOnline ? "Download" : "Origin Offline", symbol: originOnline ? "arrow.down.circle" : "wifi.slash") {
                            if originOnline {
                                store.downloadAttachmentInBackground(pasteItem)
                            } else {
                                store.showToast(
                                    "Needs \(clip.originDeviceName) online · \(formatByteSize(clip.totalSizeBytes))",
                                    symbol: "wifi.slash",
                                    kind: .warning
                                )
                            }
                        }
                    }
                    if !clip.keptOffline {
                        smartActionChip("Keep Offline", symbol: "arrow.down.to.line.circle") {
                            Task {
                                _ = await controller.performClipAction(.keepOffline, itemId: clip.id)
                                store.refresh()
                            }
                        }
                    }
                } else if clip.primaryType == "Html" || clip.primaryType == "Rtf" {
                    smartActionChip("Plain Text", symbol: "text.alignleft") {
                        performCopy(clip, mode: .plain)
                    }
                } else if pasteItem.prettyPrintedJSON() != nil {
                    smartActionChip("Prettify JSON", symbol: "curlybraces") {
                        performCopy(clip, mode: .jsonPretty)
                    }
                    smartActionChip("Minify JSON", symbol: "arrow.right.to.line.compact") {
                        performCopy(clip, mode: .jsonMinify)
                    }
                }

                smartActionChip("Details", symbol: "info.circle") {
                    detailItem = pasteItem
                }

                smartActionChip("Share", symbol: "square.and.arrow.up") {
                    shareItem = pasteItem
                }
            }
        }
    }

    private func smartActionChip(_ title: String, symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 4) {
                Image(systemName: symbol)
                    .font(.caption2.weight(.semibold))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.caption2.weight(.semibold))
                    .lineLimit(1)
            }
            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            .padding(.horizontal, 9)
            .padding(.vertical, 5)
            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
            .overlay(Capsule().stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
        }
        .buttonStyle(.plain)
    }

    @ViewBuilder
    private func clipContextMenu(_ clip: ShelfClip, pasteItem: PasteItem, originOnline: Bool) -> some View {
        Button("Copy", systemImage: "doc.on.doc") {
            performCopy(clip, mode: .default)
        }
        if clip.primaryType == "Html" || clip.primaryType == "Rtf" || clip.primaryType == "Url" || clip.isCodeSnippet {
            Button("Copy Plain Text", systemImage: "text.alignleft") {
                performCopy(clip, mode: .plain)
            }
        }
        if clip.primaryType == "Url" && UniSyncURLCleaner.hasTrackingParameters(clip.previewText) {
            Button("Copy Clean URL", systemImage: "sparkles") {
                performCopy(clip, mode: .cleanUrl)
            }
        }
        if clip.isAttachment && !clip.keptOffline {
            Button("Keep Offline", systemImage: "arrow.down.to.line.circle") {
                Task {
                    _ = await controller.performClipAction(.keepOffline, itemId: clip.id)
                    store.refresh()
                }
            }
        }
        Button(clip.isPinned ? "Unpin" : "Pin", systemImage: clip.isPinned ? "pin.slash" : "pin") {
            Task {
                _ = await controller.toggleClipPin(clip)
                store.refresh()
            }
        }

        if controller.spacesEnabled {
            Divider()
            if clip.spaceId != .work {
                Button("Move to Work Space", systemImage: "briefcase.fill") {
                    Task {
                        _ = await controller.performClipAction(.moveSpace, itemId: clip.id, spaceId: .work)
                        store.refresh()
                    }
                }
            }
            if !controller.workSafe && clip.spaceId != .personal {
                Button("Move to Personal Space", systemImage: "person.fill") {
                    Task {
                        _ = await controller.performClipAction(.moveSpace, itemId: clip.id, spaceId: .personal)
                        store.refresh()
                    }
                }
            }
            if !controller.workSafe {
                let target: ShelfSpaceId = clip.spaceId == .work ? .personal : .work
                Button("Bridge to \(target.title) (15m)", systemImage: "arrow.left.arrow.right") {
                    Task {
                        _ = await controller.performClipAction(.bridgeSpace, itemId: clip.id, spaceId: target, ttlSecs: 900)
                        store.refresh()
                    }
                }
            }
        }

        let onlineRemotePeers = controller.personalDevices.filter { !$0.isSelf && $0.online }
        if !onlineRemotePeers.isEmpty {
            Menu("Sync to Device") {
                ForEach(onlineRemotePeers) { peer in
                    Button(peer.displayName, systemImage: peer.platformSymbol) {
                        Task {
                            _ = await controller.performClipAction(.syncToPeer, itemId: clip.id, peerDeviceId: peer.deviceId)
                            store.refresh()
                        }
                    }
                }
            }
        }

        Divider()

        Button("Show Details", systemImage: "info.circle") {
            detailItem = pasteItem
        }
        Button("Share", systemImage: "square.and.arrow.up") {
            shareItem = pasteItem
        }
        Button("Select", systemImage: "checkmark.circle") {
            controller.isSelectionMode = true
            controller.toggleSelection(clipId: clip.id)
        }
        Button("Remove", systemImage: "trash", role: .destructive) {
            Task {
                _ = await controller.performClipAction(.delete, itemId: clip.id)
                store.refresh()
            }
        }
    }

    // MARK: - Isolated Team Inbox Content

    @ViewBuilder
    private var teamInboxContent: some View {
        if controller.visibleTeamItems.isEmpty {
            ContentUnavailableView {
                Label("Team Inbox is clear", systemImage: "diamond")
            } description: {
                Text("Accepted LAN Team dispatches appear here isolated from your personal clips.")
            } actions: {
                Button("Back to All Clips") {
                    Task { await controller.selectTab("all") }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            }
            .padding(.top, 24)
        } else {
            ForEach(controller.visibleTeamItems) { item in
                teamInboxCard(item)
            }
        }
    }

    private func teamInboxCard(_ item: ShelfTeamInboxItem) -> some View {
        let isRevealed = controller.revealedTeamItemIds.contains(item.teamItemId)
        let isShielded = item.markedSensitive && !isRevealed

        return VStack(alignment: .leading, spacing: 0) {
            Rectangle()
                .fill(UniSyncTokens.color("signal.team", effectiveScheme))
                .frame(height: 3)

            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 6) {
                    Text(item.teamCircleMonogram)
                        .font(.system(size: 10, weight: .bold, design: .monospaced))
                        .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 5, style: .continuous))

                    Text(item.teamCircleName)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                        .lineLimit(1)

                    if !item.isRead {
                        Circle()
                            .fill(UniSyncTokens.color("signal.team", effectiveScheme))
                            .frame(width: 6, height: 6)
                            .accessibilityLabel("Unread")
                    }

                    Spacer()

                    Text(formatByteSize(item.totalSizeBytes))
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }

                if isShielded {
                    HStack(spacing: 8) {
                        Image(systemName: "shield.lefthalf.filled.badge.checkmark")
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Shielded team clip")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                            Text("Marked sensitive · Tap Reveal to inspect")
                                .font(.caption2)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        }
                        Spacer()
                        Button("Reveal") {
                            controller.toggleTeamItemReveal(item.teamItemId)
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                        .buttonStyle(.plain)
                    }
                    .padding(10)
                    .background(UniSyncTokens.color("signal.amberSub", effectiveScheme), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                            .stroke(UniSyncTokens.color("signal.amberBdr", effectiveScheme), lineWidth: 1)
                    )
                } else {
                    Text(item.fileName ?? item.previewText)
                        .font(item.isCodeSnippet ? .system(.footnote, design: .monospaced) : .subheadline)
                        .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                        .lineLimit(4)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }

                if let note = item.note, !note.isEmpty {
                    Text("Note: \(note)")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .lineLimit(2)
                }

                HStack(spacing: 8) {
                    Text("\(item.senderDisplayName) · \(item.senderDeviceName)")
                        .font(.caption)
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                        .lineLimit(1)

                    Spacer()

                    Button {
                        performTeamCopy(item)
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("signal.team", effectiveScheme))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 5)
                            .background(UniSyncTokens.color("signal.teamSub", effectiveScheme), in: Capsule())
                    }
                    .buttonStyle(.plain)

                    Button {
                        let targetSpace: ShelfSpaceId? = controller.spacesEnabled
                            ? (controller.workSafe || controller.effectiveSpace == .work ? .work : .personal)
                            : nil
                        Task {
                            _ = await controller.performClipAction(
                                .promoteTeamItem,
                                teamItemId: item.teamItemId,
                                spaceId: targetSpace
                            )
                            store.refresh()
                        }
                    } label: {
                        Text(item.promotedPasteId != nil ? "Saved" : "Save")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 5)
                            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
                            .overlay(Capsule().stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                    }
                    .buttonStyle(.plain)
                    .disabled(item.promotedPasteId != nil)
                }
            }
            .padding(13)
        }
        .background(
            UniSyncTokens.color("surface.raised", effectiveScheme),
            in: RoundedRectangle(cornerRadius: 13, style: .continuous)
        )
        .clipShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 13, style: .continuous)
                .stroke(UniSyncTokens.color("signal.teamBdr", effectiveScheme), lineWidth: 1)
        )
        .contextMenu {
            Button("Copy", systemImage: "doc.on.doc") {
                performTeamCopy(item)
            }
            if item.markedSensitive {
                Button(isRevealed ? "Hide Sensitive Preview" : "Reveal Preview", systemImage: isRevealed ? "eye.slash" : "eye") {
                    controller.toggleTeamItemReveal(item.teamItemId)
                }
            }
            if !item.isRead {
                Button("Mark as Read", systemImage: "checkmark.circle") {
                    Task { _ = await controller.performClipAction(.markTeamRead, teamItemId: item.teamItemId) }
                }
            }
            if item.promotedPasteId == nil {
                Button("Save to My Clips", systemImage: "square.and.arrow.down") {
                    let targetSpace: ShelfSpaceId? = controller.spacesEnabled
                        ? (controller.workSafe || controller.effectiveSpace == .work ? .work : .personal)
                        : nil
                    Task {
                        _ = await controller.performClipAction(
                            .promoteTeamItem,
                            teamItemId: item.teamItemId,
                            spaceId: targetSpace
                        )
                        store.refresh()
                    }
                }
            }
            Button("Dismiss", systemImage: "xmark.circle", role: .destructive) {
                Task { _ = await controller.performClipAction(.dismissTeamItem, teamItemId: item.teamItemId) }
            }
        }
    }

    // MARK: - Copy & Store Bridge Helpers

    private func resolvedPasteItem(for clip: ShelfClip) -> PasteItem {
        if let uuid = UUID(uuidString: clip.id),
           let existing = store.items.first(where: { $0.id == uuid }) {
            return existing
        }
        return clip.toPasteItem()
    }

    private func performCopy(_ clip: ShelfClip, mode: ShelfCopyMode, burnOtp: Bool = false) {
        let pasteItem = resolvedPasteItem(for: clip)
        Task {
            guard let resp = await controller.copyClip(
                clip,
                mode: mode,
                promote: true,
                burnOtp: burnOtp,
                emitNotice: false
            ) else {
                return
            }
            if mode == .default && clip.isAttachment {
                store.copy(pasteItem)
            } else {
                let text = resp.text.isEmpty ? pasteItem.text : resp.text
                store.writeLocalText(
                    text,
                    expirationDate: clip.expiresAt,
                    toastMessage: resp.burned ? "Copied & burned code" : mode.toastLabel,
                    promoteItemID: nil
                )
            }
            store.refresh()
        }
    }

    private func performTeamCopy(_ item: ShelfTeamInboxItem) {
        Task {
            guard let resp = await controller.copyTeamItem(item, mode: .default, emitNotice: false) else { return }
            let text = resp.text.isEmpty ? item.previewText : resp.text
            store.writeLocalText(
                text,
                expirationDate: item.expiresAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) },
                toastMessage: "Copied (Team Inbox)",
                promoteItemID: nil
            )
            if !item.isRead {
                _ = await controller.performClipAction(.markTeamRead, teamItemId: item.teamItemId)
            }
        }
    }

    // MARK: - Styling Helpers

    private func spaceBadge(_ space: ShelfSpaceId, isBridged: Bool) -> some View {
        let fg = space == .work
            ? UniSyncTokens.color("signal.work", effectiveScheme)
            : UniSyncTokens.color("signal.personal", effectiveScheme)
        let bg = space == .work
            ? UniSyncTokens.color("signal.workSub", effectiveScheme)
            : UniSyncTokens.color("signal.personalSub", effectiveScheme)
        let bdr = space == .work
            ? UniSyncTokens.color("signal.workBdr", effectiveScheme)
            : UniSyncTokens.color("signal.personalBdr", effectiveScheme)

        return HStack(spacing: 3) {
            Image(systemName: isBridged ? "arrow.left.arrow.right" : space.symbol)
                .font(.system(size: 8, weight: .bold))
                .accessibilityHidden(true)
            Text(isBridged ? "\(space.title) · Bridged" : space.title)
                .font(.system(size: 10, weight: .semibold))
        }
        .foregroundStyle(fg)
        .padding(.horizontal, 6)
        .padding(.vertical, 2)
        .background(bg, in: Capsule())
        .overlay(Capsule().stroke(bdr, lineWidth: 1))
    }

    private func spaceAccentColor(for scope: ShelfSpaceScope) -> Color {
        switch scope {
        case .work: UniSyncTokens.color("signal.work", effectiveScheme)
        case .personal: UniSyncTokens.color("signal.personal", effectiveScheme)
        case .both: appearance.accent.fg(for: effectiveScheme)
        }
    }

    private func spaceOnSolidColor(for scope: ShelfSpaceScope) -> Color {
        switch scope {
        case .work: UniSyncTokens.color("signal.workInk", effectiveScheme)
        case .personal: UniSyncTokens.color("status.success.onSolid", effectiveScheme)
        case .both: appearance.accent.onSolid(for: effectiveScheme)
        }
    }

    private func spaceSubtleColor(for scope: ShelfSpaceScope) -> Color {
        switch scope {
        case .work: UniSyncTokens.color("signal.workSub", effectiveScheme)
        case .personal: UniSyncTokens.color("signal.personalSub", effectiveScheme)
        case .both: appearance.accent.color("subtle", for: effectiveScheme)
        }
    }

    private func spaceBorderColor(for scope: ShelfSpaceScope) -> Color {
        switch scope {
        case .work: UniSyncTokens.color("signal.workBdr", effectiveScheme)
        case .personal: UniSyncTokens.color("signal.personalBdr", effectiveScheme)
        case .both: appearance.accent.color("border", for: effectiveScheme)
        }
    }

    private func deviceTintColor(for tab: ShelfTabDescriptor) -> Color {
        UniSyncTokens.color("deviceTint.slot\(tab.normalizedColorSlot)", effectiveScheme)
    }

    private func deviceTintName(_ slot: Int) -> String {
        switch ((slot % 8) + 8) % 8 {
        case 0: "Iris"
        case 1: "Coral"
        case 2: "Violet"
        case 3: "Mint"
        case 4: "Amber"
        case 5: "Rose"
        case 6: "Sky"
        default: "Slate"
        }
    }

    private func contentDotColor(for clip: ShelfClip) -> Color {
        if clip.isOtp { return UniSyncTokens.color("contentType.otp", effectiveScheme) }
        if clip.primaryType == "Color", let parsed = clip.parsedColor { return parsed.color }
        if clip.primaryType == "Image" { return UniSyncTokens.color("contentType.image", effectiveScheme) }
        if clip.isCodeSnippet { return UniSyncTokens.color("contentType.code", effectiveScheme) }
        if clip.primaryType == "Url" { return UniSyncTokens.color("contentType.url", effectiveScheme) }
        if clip.primaryType == "File" { return UniSyncTokens.color("contentType.file", effectiveScheme) }
        if clip.primaryType == "Html" || clip.primaryType == "Rtf" {
            return UniSyncTokens.color("contentType.html", effectiveScheme)
        }
        return UniSyncTokens.color("contentType.text", effectiveScheme)
    }

    private func formatByteSize(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }
}

// MARK: - Tab Preferences & Device Overflow Sheet

private struct QuickShelfPreferencesSheet: View {
    @ObservedObject var controller: QuickShelfController
    let onSelectDeviceTab: (String) -> Void
    let onBeginRename: (ShelfTabDescriptor) -> Void

    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dismiss) private var dismiss

    @State private var showingArchived = false
    @State private var confirmResetAll = false

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private struct DefaultTabOption: Identifiable {
        let id: String
        let label: String
    }

    private var defaultTabOptions: [DefaultTabOption] {
        var options: [DefaultTabOption] = [
            DefaultTabOption(id: "all", label: "All Clips"),
            DefaultTabOption(id: "pinned", label: "Pinned"),
        ]
        var seen: Set<String> = ["all", "pinned"]
        if controller.showTeamTab {
            options.append(DefaultTabOption(id: "team", label: "Team Inbox"))
            seen.insert("team")
        }
        for tab in controller.allManageableDeviceTabs where seen.insert(tab.deviceId).inserted {
            let label = tab.isTeam ? "\(tab.displayName) (\(tab.teamName ?? "Team"))" : tab.displayName
            options.append(DefaultTabOption(id: tab.deviceId, label: label))
        }
        for dev in controller.zeroClipDevices where seen.insert(dev.deviceId).inserted {
            options.append(DefaultTabOption(id: dev.deviceId, label: "\(dev.displayName) (No clips)"))
        }
        for dev in controller.archivedDevices where seen.insert(dev.deviceId).inserted {
            options.append(DefaultTabOption(id: dev.deviceId, label: "\(dev.displayName) (Archived)"))
        }
        let current = controller.prefs.defaultTab
        if !seen.contains(current) {
            options.append(DefaultTabOption(id: current, label: "Saved Device"))
        }
        return options
    }

    var body: some View {
        NavigationStack {
            List {
                // Default Tab
                Section("Default Tab") {
                    Picker(
                        "Open Quick Shelf on",
                        selection: Binding(
                            get: { controller.prefs.defaultTab },
                            set: { next in
                                Task { await controller.setDefaultTab(next) }
                            }
                        )
                    ) {
                        ForEach(defaultTabOptions) { option in
                            Text(option.label).tag(option.id)
                        }
                    }
                    .tint(appearance.accent.fg(for: effectiveScheme))
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Visible Device Tabs (Reorder / Pin / Tint / Rename / Hide)
                Section {
                    if controller.visibleDeviceTabs.isEmpty {
                        Text("No visible device tabs in the current Space.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(Array(controller.visibleDeviceTabs.enumerated()), id: \.element.id) { index, tab in
                            visibleTabPreferenceRow(tab, index: index, total: controller.visibleDeviceTabs.count)
                        }
                        .onMove { source, destination in
                            Task { await controller.moveVisibleTab(from: source, to: destination) }
                        }
                    }
                } header: {
                    Text("Visible Device Tabs")
                } footer: {
                    Text("Pin favorite devices to keep them first, reorder tabs, assign hardware tints, or hide tabs you rarely filter.")
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Hidden Device Tabs
                if !controller.hiddenDeviceTabs.isEmpty {
                    Section("Hidden Tabs") {
                        ForEach(controller.hiddenDeviceTabs) { tab in
                            HStack(spacing: 10) {
                                Image(systemName: tab.platformSymbol)
                                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(tab.displayName)
                                        .font(.subheadline.weight(.medium))
                                    Text(tab.isTeam ? "\(tab.teamName ?? "Team") · \(tab.memberName ?? "")" : tab.platform)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button("Show") {
                                    Task { await controller.setDeviceTabHidden(deviceId: tab.deviceId, hidden: false) }
                                }
                                .buttonStyle(.bordered)
                                .tint(appearance.accent.fg(for: effectiveScheme))
                            }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                // Zero-Clip Connected Devices (Desktop Overflow Parity)
                if !controller.zeroClipDevices.isEmpty {
                    Section("Connected · No Clips Yet") {
                        ForEach(controller.zeroClipDevices) { device in
                            let desc = ShelfTabDescriptor(from: device)
                            HStack(spacing: 10) {
                                Image(systemName: desc.platformSymbol)
                                    .foregroundStyle(UniSyncTokens.color("deviceTint.slot\(desc.normalizedColorSlot)", effectiveScheme))
                                    .frame(width: 24)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(desc.displayName)
                                        .font(.subheadline.weight(.medium))
                                    Text("\(desc.platform) · \(desc.online ? "Ready" : "Offline")")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Button(desc.isPinnedTab ? "Unpin" : "Pin") {
                                    Task { await controller.togglePinDeviceTab(deviceId: desc.deviceId, currentlyPinned: desc.isPinnedTab) }
                                }
                                .font(.caption.weight(.semibold))
                                .buttonStyle(.bordered)
                            }
                            .contentShape(Rectangle())
                            .onTapGesture {
                                onSelectDeviceTab(desc.deviceId)
                            }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                // Archived Devices (Desktop Overflow Parity)
                if !controller.archivedDevices.isEmpty {
                    Section {
                        DisclosureGroup("Archived Devices (\(controller.archivedDevices.count))", isExpanded: $showingArchived) {
                            ForEach(controller.archivedDevices) { device in
                                let desc = ShelfTabDescriptor(from: device)
                                Button {
                                    onSelectDeviceTab(desc.deviceId)
                                } label: {
                                    HStack(spacing: 10) {
                                        Image(systemName: desc.platformSymbol)
                                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                            .frame(width: 24)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(desc.displayName)
                                                .font(.subheadline.weight(.medium))
                                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                            Text("\(desc.platform) · \(desc.totalClips) historical clip\(desc.totalClips == 1 ? "" : "s")")
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                        }
                                        Spacer()
                                        Image(systemName: "chevron.right")
                                            .font(.caption)
                                            .foregroundStyle(.tertiary)
                                    }
                                }
                            }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                // Spaces Scope & Visibility Controls
                Section("Spaces & Visibility") {
                    Toggle(
                        "Enable UniSync Spaces",
                        isOn: Binding(
                            get: { controller.spacesEnabled },
                            set: { enabled in
                                Task { await controller.setSpacesEnabled(enabled) }
                            }
                        )
                    )
                    .tint(appearance.accent.solid(for: effectiveScheme))

                    if controller.spacesEnabled {
                        Toggle(
                            "Work Safe (Lock Personal Space)",
                            isOn: Binding(
                                get: { controller.workSafe },
                                set: { enabled in
                                    Task { await controller.setWorkSafe(enabled) }
                                }
                            )
                        )
                        .tint(UniSyncTokens.color("signal.work", effectiveScheme))
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Reset Preferences
                Section {
                    Button(role: .destructive) {
                        confirmResetAll = true
                    } label: {
                        Label("Reset All Tab Preferences", systemImage: "arrow.counterclockwise")
                    }
                    .disabled(controller.isSavingPrefs)
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Shelf Tabs & Spaces")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    EditButton()
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .confirmationDialog(
                "Reset all Quick Shelf tab preferences?",
                isPresented: $confirmResetAll,
                titleVisibility: .visible
            ) {
                Button("Reset Preferences", role: .destructive) {
                    Task { await controller.resetPreferences(deviceId: nil) }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Clears custom aliases, pinned tabs, tab order, hidden tabs, and resets the default tab to All Clips.")
            }
        }
    }

    private func visibleTabPreferenceRow(_ tab: ShelfTabDescriptor, index: Int, total: Int) -> some View {
        let tint = UniSyncTokens.color("deviceTint.slot\(tab.normalizedColorSlot)", effectiveScheme)

        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                ZStack(alignment: .bottomTrailing) {
                    Image(systemName: tab.platformSymbol)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(tint)
                        .frame(width: 28, height: 28)
                        .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Circle())
                    Circle()
                        .fill(
                            tab.online
                                ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                : UniSyncTokens.color("text.disabled", effectiveScheme)
                        )
                        .frame(width: 7, height: 7)
                }

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 5) {
                        Text(tab.displayName)
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                        if tab.isSelf {
                            UniSyncPill(text: "This device", variant: .accent)
                        } else if tab.isTeam, let teamName = tab.teamName {
                            UniSyncPill(text: teamName, symbol: "diamond.fill", variant: .status("syncing"))
                        }
                    }
                    Text(
                        tab.isTeam
                            ? "\(tab.memberName ?? "Teammate") · \(tab.online ? "Online" : "Offline")"
                            : "\(tab.platform) · \(tab.totalClips) clips · \(tab.spaceRole.title)"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                }

                Spacer(minLength: 4)

                Button {
                    onSelectDeviceTab(tab.deviceId)
                } label: {
                    Text("Open")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.borderless)
                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
            }

            HStack(spacing: 8) {
                Button {
                    Task { await controller.togglePinDeviceTab(deviceId: tab.deviceId, currentlyPinned: tab.isPinnedTab) }
                } label: {
                    Label(tab.isPinnedTab ? "Pinned" : "Pin", systemImage: tab.isPinnedTab ? "pin.fill" : "pin")
                        .font(.caption2.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .tint(tab.isPinnedTab ? UniSyncTokens.color("signal.amber", effectiveScheme) : UniSyncTokens.color("text.secondary", effectiveScheme))

                Button {
                    onBeginRename(tab)
                } label: {
                    Label("Rename", systemImage: "pencil")
                        .font(.caption2.weight(.semibold))
                }
                .buttonStyle(.bordered)

                Button {
                    Task { await controller.setDeviceTabHidden(deviceId: tab.deviceId, hidden: true) }
                } label: {
                    Label("Hide", systemImage: "eye.slash")
                        .font(.caption2.weight(.semibold))
                }
                .buttonStyle(.bordered)

                Spacer(minLength: 0)

                Button {
                    Task { await controller.moveTab(deviceId: tab.deviceId, direction: -1) }
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.caption2.weight(.bold))
                }
                .buttonStyle(.bordered)
                .disabled(index == 0)
                .accessibilityLabel("Move \(tab.displayName) up")

                Button {
                    Task { await controller.moveTab(deviceId: tab.deviceId, direction: 1) }
                } label: {
                    Image(systemName: "arrow.down")
                        .font(.caption2.weight(.bold))
                }
                .buttonStyle(.bordered)
                .disabled(index >= total - 1)
                .accessibilityLabel("Move \(tab.displayName) down")
            }

            // 8 Hardware Tint Swatches
            HStack(spacing: 8) {
                Text("Tint")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                ForEach(0..<8, id: \.self) { slot in
                    let swatch = UniSyncTokens.color("deviceTint.slot\(slot)", effectiveScheme)
                    let active = tab.normalizedColorSlot == slot
                    Button {
                        Task { await controller.setDeviceTint(deviceId: tab.deviceId, colorSlot: slot) }
                    } label: {
                        Circle()
                            .fill(swatch)
                            .frame(width: 18, height: 18)
                            .overlay {
                                if active {
                                    Circle()
                                        .stroke(UniSyncTokens.color("text.primary", effectiveScheme), lineWidth: 2)
                                        .padding(-2)
                                }
                            }
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Tint slot \(slot)")
                }
            }
        }
        .padding(.vertical, 4)
    }
}
