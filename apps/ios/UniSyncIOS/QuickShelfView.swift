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
    @StateObject private var controller: QuickShelfController
    @State private var confirmingDelete = false
    @State private var pinnedDeletion: [String]?
    @State private var detailItem: PasteItem?
    @State private var shareItem: PasteItem?
    @State private var showingPreferences = false
    @State private var renamingDevice: ShelfTabDescriptor?
    @State private var renameDraft = ""
    @FocusState private var searchFocused: Bool

    init(controller: QuickShelfController? = nil, startPinned: Bool = false) {
        let resolved = controller ?? QuickShelfController(startPinned: startPinned) { operation, args in
            try await MobileWorkspace.request(operation, args)
        }
        _controller = StateObject(wrappedValue: resolved)
    }

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    // Only observe metadata. Avoid retaining a second copy of the clipboard
    // payloads, and ignore routine status polls with no relevant changes.
    private struct ShelfRevision: Equatable {
        struct Clip: Equatable {
            let id: UUID
            let updated: Date
            let copied: Date
            let copiedLogical: UInt32
            let pinned: Bool
        }
        struct Peer: Equatable {
            let id: String
            let name: String
            let online: Bool
        }
        let ready: Bool
        let clips: [Clip]
        let peers: [Peer]
        let codes: [UUID]
        let summary: WorkspaceSummary?
    }

    private var revision: ShelfRevision {
        ShelfRevision(
            ready: store.nativeReady,
            clips: store.items.map {
                .init(id: $0.id, updated: $0.updatedAt, copied: $0.copiedAt,
                      copiedLogical: $0.copiedLogical, pinned: $0.pinned)
            },
            peers: store.circle.peers.map { .init(id: $0.deviceId, name: $0.name, online: $0.online) },
            codes: store.activeOtps.map(\.id),
            summary: store.workspaceSummary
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
        .task(id: revision) {
            if hasLoadedContent {
                do { try await Task.sleep(for: .milliseconds(180)) } catch { return }
            }
            await controller.refreshAll(applyDefaultTab: true)
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { Task { await controller.refreshAll() } }
        }
        .onChange(of: controller.spaces) { _, _ in
            store.refresh()
        }
        .task(id: controller.nextExpiry) {
            guard let expiry = controller.nextExpiry else { return }
            while expiry.timeIntervalSinceNow > 0 {
                let delay = min(max(expiry.timeIntervalSinceNow, 0.01), 3600)
                do { try await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000)) }
                catch { return }
            }
            controller.discardExpired()
        }
        .onChange(of: controller.items.map { $0.id.lowercased() }) { _, ids in
            if let id = detailItem?.id, !ids.contains(id.uuidString.lowercased()) { detailItem = nil }
            if let id = shareItem?.id, !ids.contains(id.uuidString.lowercased()) { shareItem = nil }
        }
        .onDisappear {
            controller.cancelPendingTasks()
        }
        .onChange(of: controller.noticeMessage) { _, newNotice in
            guard let newNotice, !newNotice.isEmpty else { return }
            store.showToast(newNotice, symbol: "checkmark.circle.fill", kind: .info)
            controller.noticeMessage = nil
        }
        .onChange(of: controller.undoWarning) { _, warning in
            guard let warning else { return }
            store.showToast(warning, symbol: "exclamationmark.triangle.fill", kind: .warning)
            controller.undoWarning = nil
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
        }
        .sheet(item: $detailItem) { item in
            PasteDetailSheet(item: item, shelfSpaces: controller.spaces)
                .presentationDetents(item.type == .file || item.type == .image ? [.large] : [.medium, .large])
                .presentationDragIndicator(.visible)
        }
        .sheet(item: $shareItem) { item in
            NavigationStack { ShareSheetView(ids: [item.id], source: item) }
                .modifier(SpaceChangeCover(itemID: item.id, close: { shareItem = nil }))
                .tint(appearance.accent.fg(for: effectiveScheme))
                .presentationDetents([.medium, .large])
        }
        .alert("Delete this pinned clip?", isPresented: Binding(
            get: { pinnedDeletion != nil }, set: { if !$0 { pinnedDeletion = nil } }
        ), presenting: pinnedDeletion) { ids in
            Button("Delete", role: .destructive) { deleteClips(ids) }
            Button("Cancel", role: .cancel) {}
        }
        .alert(
            "Rename device tab",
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
                Button("Reset name") {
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
                    Task { await OwnerCheck.setWorkSafe(next, on: controller) }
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
                    .minimumTouchTarget()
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
                                .font(.caption.weight(.semibold))
                                .accessibilityHidden(true)
                            Text(scope.title)
                                .font(.caption.weight(.semibold))
                        }
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .foregroundStyle(
                            isSelected
                                ? appearance.accent.fg(for: effectiveScheme)
                                : locked
                                    ? UniSyncTokens.color("text.disabled", effectiveScheme)
                                    : UniSyncTokens.color("text.secondary", effectiveScheme)
                        )
                        .background(
                            isSelected
                                ? appearance.accent.color("subtle", for: effectiveScheme)
                                : UniSyncTokens.color("surface.overlay", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(
                                    isSelected
                                        ? appearance.accent.color("border", for: effectiveScheme)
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
                .font(.caption)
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
            return "Personal clips and personal-only devices are hidden while Work Safe is active."
        }
        switch controller.effectiveSpace {
        case .work:
            return "Showing Work clips, work/dual devices, and Team member devices."
        case .personal:
            return "Showing Personal clips and Personal or shared devices. Team device tabs are hidden; team inbox stays separate."
        case .both:
            return "Showing Personal and Work clips from your devices and team devices."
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
                            .font(.caption.weight(.semibold))
                            .lineLimit(1)
                        Button {
                            Task { await controller.selectTab("all") }
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption.weight(.semibold))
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
                        .font(.caption.weight(.semibold).monospacedDigit())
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
                            .minimumTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear search")
                    .accessibilityIdentifier("quickShelf.clearSearch")
                }
            }
            .padding(.horizontal, 10)
            .frame(minHeight: 44)
            .background(
                UniSyncTokens.color("surface.raised", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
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
                            : appearance.accent.fg(for: effectiveScheme)
                    )
                    .frame(width: 44, height: 44)
                    .background(
                        controller.typeFilter == .all
                            ? UniSyncTokens.color("surface.raised", effectiveScheme)
                            : appearance.accent.color("subtle", for: effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .stroke(controller.typeFilter == .all
                                ? UniSyncTokens.color("border.subtle", effectiveScheme)
                                : appearance.accent.color("border", for: effectiveScheme), lineWidth: 1)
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
                        .frame(width: 44, height: 44)
                        .background(
                            controller.isSelectionMode
                                ? appearance.accent.color("subtle", for: effectiveScheme)
                                : UniSyncTokens.color("surface.raised", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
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
                        .frame(width: 44, height: 44)
                        .background(
                            UniSyncTokens.color("surface.raised", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                        )

                    if controller.overflowDeviceCount > 0 {
                        Text("+\(controller.overflowDeviceCount)")
                            .font(.caption.weight(.semibold).monospacedDigit())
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
                            title: "Team inbox",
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
                                    .font(.caption.weight(.semibold).monospacedDigit())
                                Image(systemName: "chevron.down")
                                    .font(.caption.weight(.semibold))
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
        let selectedBg = appearance.accent.color("subtle", for: effectiveScheme)
        let selectedFg = appearance.accent.fg(for: effectiveScheme)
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
                        .font(.caption.weight(.semibold).monospacedDigit())
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(
                            isSelected
                                ? UniSyncTokens.color("surface.raised", effectiveScheme)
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
            .overlay(Capsule().stroke(isSelected ? appearance.accent.color("border", for: effectiveScheme) : idleBorder, lineWidth: 1))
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
                        .foregroundStyle(isSelected ? appearance.accent.fg(for: effectiveScheme) : tint)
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
                                    ? appearance.accent.color("subtle", for: effectiveScheme)
                                    : UniSyncTokens.color("surface.raised", effectiveScheme),
                                lineWidth: 1.2
                            )
                        )
                        .offset(x: 3, y: 2)
                }

                if tab.isTeam, let monogram = tab.teamMonogram {
                    Text(monogram)
                        .font(.system(.caption, design: .monospaced).weight(.semibold))
                        .foregroundStyle(
                            isSelected
                                ? appearance.accent.fg(for: effectiveScheme)
                                : UniSyncTokens.color("signal.team", effectiveScheme)
                        )
                        .padding(.horizontal, 4)
                        .padding(.vertical, 1)
                        .background(
                            isSelected
                                ? UniSyncTokens.color("surface.raised", effectiveScheme)
                                : UniSyncTokens.color("signal.teamSub", effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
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
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(
                            isSelected
                                ? appearance.accent.fg(for: effectiveScheme)
                                : UniSyncTokens.color("text.tertiary", effectiveScheme)
                        )
                        .accessibilityHidden(true)
                }

                if count > 0 || !controller.query.isEmpty {
                    Text("\(count)")
                        .font(.caption.weight(.semibold).monospacedDigit())
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(
                            isSelected
                                ? UniSyncTokens.color("surface.raised", effectiveScheme)
                                : UniSyncTokens.color("surface.overlay", effectiveScheme),
                            in: Capsule()
                        )
                }
            }
            .foregroundStyle(
                isSelected
                    ? appearance.accent.fg(for: effectiveScheme)
                    : UniSyncTokens.color("text.primary", effectiveScheme)
            )
            .padding(.horizontal, 12)
            .frame(minHeight: 34)
            .background(
                isSelected
                    ? appearance.accent.color("subtle", for: effectiveScheme)
                    : UniSyncTokens.color("surface.raised", effectiveScheme),
                in: Capsule()
            )
            .overlay(
                Capsule().stroke(
                    isSelected
                        ? appearance.accent.color("border", for: effectiveScheme)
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
            Label(tab.isPinnedTab ? "Unpin tab" : "Pin tab", systemImage: tab.isPinnedTab ? "pin.slash" : "pin")
        }

        Button {
            renamingDevice = tab
            renameDraft = tab.localAlias ?? tab.displayName
        } label: {
            Label("Rename tab…", systemImage: "pencil")
        }

        Button {
            Task { await controller.setDefaultTab(tab.deviceId) }
        } label: {
            Label("Set as default tab", systemImage: "star")
        }

        Menu("Color") {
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
            Menu("Space for this device") {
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
            Label("Hide tab", systemImage: "eye.slash")
        }

        Button {
            Task { await controller.resetPreferences(deviceId: tab.deviceId) }
        } label: {
            Label("Reset tab preferences", systemImage: "arrow.counterclockwise")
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

                Button("Search all") {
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
                                    .font(.caption.weight(.semibold))
                                Text("\(hit.hitCount)")
                                    .font(.caption.weight(.semibold).monospacedDigit())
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
                    .font(.caption.weight(.semibold))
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
        let selection = Set(controller.selectedClipIds)
        let selectedClips = controller.visibleClips.filter { selection.contains($0.id) }
        let selectedIds = selectedClips.map(\.id)
        let allPinned = !selectedClips.isEmpty && selectedClips.allSatisfy(\.isPinned)
        let deviceCount = Set(selectedClips.map(\.originDeviceId)).count

        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(
                    selectedIds.isEmpty
                        ? "Tap clips to select"
                        : "\(selectedIds.count) selected · \(deviceCount) device\(deviceCount == 1 ? "" : "s")"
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

            if !selectedIds.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        Button {
                            let ids = selectedIds
                            Task {
                                _ = await controller.setBatchPin(itemIds: ids, pinned: !allPinned)
                                store.refresh()
                            }
                        } label: {
                            Label(allPinned ? "Unpin" : "Pin", systemImage: allPinned ? "pin.slash" : "pin")
                                .font(.caption.weight(.semibold))
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))

                    if controller.spacesEnabled && !controller.workSafe &&
                        !selectedClips.contains(where: { $0.isBridged && $0.bridgedExpiresAtMs == nil }) {
                            Button {
                                let ids = selectedIds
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

                                Button {
                                    let ids = selectedIds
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

                        Button {
                            if selectedIds.count > 1 { confirmingDelete = true } else { requestDelete(selectedIds) }
                        } label: {
                            Label("Delete", systemImage: "trash")
                                .font(.caption.weight(.semibold))
                        }
                        .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
                        .confirmationDialog(
                            "Delete \(selectedIds.count) clips?", isPresented: $confirmingDelete, titleVisibility: .visible
                        ) {
                            Button("Delete \(selectedIds.count) clips", role: .destructive) { deleteClips(selectedIds) }
                            Button("Cancel", role: .cancel) {}
                        } message: {
                            Text("You can undo a single delete, but not this one.")
                        }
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
                Text("Quick Shelf unavailable")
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
                    if clip.isOtp && controller.isSelectionMode {
                        Button {
                            controller.toggleSelection(clipId: clip.id)
                        } label: {
                            Label(clip.otpInfo?.displayServiceName ?? "Verification code",
                                  systemImage: controller.selectedClipIds.contains(clip.id) ? "checkmark.circle.fill" : "circle")
                                .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                        }
                    } else if clip.isOtp {
                        shelfOtpCard(clip)
                } else {
                    shelfClipCard(clip)
                }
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
                    Text(controller.isLoadingMore ? "Loading more…" : "Load more clips")
                }
                .frame(maxWidth: .infinity)
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme, fullWidth: true))
            .disabled(controller.isLoadingMore)
            .padding(.top, 4)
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
            Text(emptyPersonalDescription).foregroundStyle(.secondaryText)
        } actions: {
            if shouldShowCrossDeviceEscapeBanner {
                Button("Search all (\(controller.remoteHitTotal))") {
                    Task { await controller.selectTab("all") }
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
            } else if !controller.query.isEmpty || controller.typeFilter != .all {
                Button("Reset filters") {
                    Task { await controller.clearSearchAndFilters() }
                }
                .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
            } else if controller.activeTab != "all" {
                Button("Show all devices") {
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
        if controller.workSafe { return "No Work clips" }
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
            return "There are matches on your other devices."
        }
        if controller.workSafe {
            return "Work Safe is active. Personal clips remain hidden until unlocked."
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
                let countdown = pasteItem.formattedOtpCountdown(at: context.date)
                let expiringSoon = (remaining ?? 300) <= 60

                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Image(systemName: "key.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("signal.amber", effectiveScheme))
                            .accessibilityHidden(true)

                        Text(otp.displayServiceName)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .lineLimit(1)

                        UniSyncPill(text: otp.channel.title, symbol: otp.channel.symbol, variant: .accent)

                        if controller.spacesEnabled {
                            spaceBadge(clip.spaceId, isBridged: clip.isBridged)
                        }

                        Spacer(minLength: 4)

                        if let countdown {
                            HStack(spacing: 4) {
                                Image(systemName: "timer")
                                    .font(.caption.weight(.semibold))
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
                    }

                    HStack(spacing: 10) {
                        OtpCodeText(otp: otp, masked: masked)
                            .font(.system(.title2, design: .monospaced).weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))

                        Spacer()

                        Button {
                            store.toggleRevealOtp(pasteItem)
                        } label: {
                            Image(systemName: masked ? "eye" : "eye.slash")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .frame(minWidth: 44, minHeight: 44)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(masked ? "Show code" : "Hide code")
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(
                        UniSyncTokens.color("code.bg", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                    )

                    HStack(spacing: 8) {
                        Button {
                            performCopy(clip, mode: .default, burnOtp: true)
                        } label: {
                            Label("Copy and delete", systemImage: "doc.on.doc")
                                .font(.footnote.weight(.semibold))
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))

                        Button {
                            performCopy(clip, mode: .default, burnOtp: store.otpConfig.burnAfterPaste)
                        } label: {
                            Image(systemName: "doc.on.doc")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .frame(width: 44, height: 44)
                                .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Copy verification code")

                        Button {
                            Task {
                                _ = await controller.performClipAction(.burnOtp, itemId: clip.id)
                                store.refresh()
                            }
                        } label: {
                            Image(systemName: "trash")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .frame(width: 44, height: 44)
                                .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Delete code")
                    }

                    HStack(spacing: 6) {
                        Text(clip.originDeviceName)
                        Text("·")
                        Text("Kept at the top")
                        Spacer()
                        Menu("Not a code") {
                            NotACodeButtons { suppressSender in
                                Task {
                                    _ = await controller.performClipAction(.dismissOtp, itemId: clip.id, suppressSender: suppressSender)
                                    store.refresh()
                                }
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
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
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

                    // The card holds real buttons, so this label is what opens it for VoiceOver and Switch Control.
                    Text(clip.typeDisplayLabel)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                        .lineLimit(1)
                        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
                        .accessibilityHint(controller.isSelectionMode ? "Selects this clip" : "Opens details")
                        .accessibilityAction { openOrSelect(clip, pasteItem: pasteItem) }

                    if controller.spacesEnabled {
                        spaceBadge(clip.spaceId, isBridged: clip.isBridged)
                    }

                    if clip.keptOffline {
                        Image(systemName: "arrow.down.to.line.circle.fill")
                            .font(.caption)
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
                                .minimumTouchTarget()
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
                        .buttonStyle(MinimumTargetButtonStyle())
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
                            store.copyDerivedText(value, from: pasteItem, toast: toast)
                        },
                        onOpenURL: { url in store.whenVisible(pasteItem.id) { openURL(url) } }
                    )
                }

                // Footer
                HStack(spacing: 6) {
                    Image(systemName: originDev?.platformSymbol ?? "laptopcomputer")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(tint)
                        .opacity(originOnline ? 1.0 : 0.5)
                        .accessibilityHidden(true)

                    PresenceDot(online: originOnline, size: 6, scheme: effectiveScheme)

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

                    ClipAge(date: clip.copiedAt)
                        .font(.caption.monospacedDigit())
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
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(
                    isSelected
                        ? appearance.accent.color("border", for: effectiveScheme)
                        : UniSyncTokens.color("border.subtle", effectiveScheme),
                    lineWidth: isSelected ? 1.5 : 1
                )
        )
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .onTapGesture { openOrSelect(clip, pasteItem: pasteItem) }
        .contextMenu {
            clipContextMenu(clip, pasteItem: pasteItem, originOnline: originOnline)
        }
    }

    private func openOrSelect(_ clip: ShelfClip, pasteItem: PasteItem) {
        if controller.isSelectionMode {
            controller.toggleSelection(clipId: clip.id)
        } else {
            detailItem = pasteItem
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
                    .font(.caption.weight(.semibold).monospacedDigit())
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
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                            )
                        if let ocr = clip.ocrText, !ocr.isEmpty {
                            Text("Has text")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(UniSyncTokens.color("surface.raised", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .padding(6)
                        }
                    }
                } else {
                    HStack(spacing: 8) {
                        Image(systemName: "photo")
                            .foregroundStyle(UniSyncTokens.color("contentType.image", effectiveScheme))
                            .accessibilityHidden(true)
                        Text(clip.blobCachedLocally ? "Open details to see the image" : "Available on demand")
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
                    .background(UniSyncTokens.color("surface.recess", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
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
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                    }
                    if clip.totalSizeBytes > 0 {
                        Text(formatByteSize(clip.totalSizeBytes))
                            .font(.caption.monospacedDigit())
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
                            .font(.system(.headline, design: .monospaced).weight(.semibold))
                        Spacer()
                        Text("\(Int((parsed.alpha * 100).rounded()))%")
                            .font(.caption.weight(.semibold).monospacedDigit())
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.white.opacity(0.24), in: Capsule())
                    }
                    .foregroundStyle(isLightSwatch ? Color(hex: "#0A0C10") : Color(hex: "#F3F5FA"))
                    .padding(.horizontal, 12)
                    .frame(height: 48)
                    .background(parsed.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
                    )

                    Text("\(parsed.rgb) · \(parsed.oklch)")
                        .font(.system(.caption, design: .monospaced))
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
                    .font(.system(.caption, design: .monospaced).weight(.semibold))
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
            .background(UniSyncTokens.color("surface.recess", effectiveScheme), in: RoundedRectangle(cornerRadius: 8, style: .continuous))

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
                    if let clean = UniSyncURLCleaner.cleanURLString(from: clip.previewText), let url = URL(string: clean) {
                        smartActionChip("Open", symbol: "safari") {
                            store.whenVisible(pasteItem.id) { openURL(url) }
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
                    smartActionChip("CSS variable", symbol: "chevron.left.forwardslash.chevron.right") {
                        performCopy(clip, mode: .colorCss)
                    }
                } else if clip.isCodeSnippet {
                    smartActionChip("Code fence", symbol: "doc.plaintext") {
                        performCopy(clip, mode: .codeFence)
                    }
                    smartActionChip("Plain text", symbol: "text.alignleft") {
                        performCopy(clip, mode: .plain)
                    }
                } else if clip.primaryType == "Image" {
                    if let ocr = clip.ocrText, !ocr.isEmpty {
                        smartActionChip("Copy text", symbol: "text.viewfinder") {
                            performCopy(clip, mode: .ocr)
                        }
                    } else {
                        smartActionChip("Extract text", symbol: "text.viewfinder") {
                            store.extractImageOcrInBackground(pasteItem)
                        }
                    }
                    if !clip.keptOffline {
                        smartActionChip("Keep offline", symbol: "arrow.down.to.line.circle") {
                            Task {
                                _ = await controller.performClipAction(.keepOffline, itemId: clip.id)
                                store.refresh()
                            }
                        }
                    }
                } else if clip.primaryType == "File" {
                    if !clip.blobCachedLocally {
                        smartActionChip(originOnline ? "Download" : "Source is offline", symbol: originOnline ? "arrow.down.circle" : "wifi.slash") {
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
                        smartActionChip("Keep offline", symbol: "arrow.down.to.line.circle") {
                            Task {
                                _ = await controller.performClipAction(.keepOffline, itemId: clip.id)
                                store.refresh()
                            }
                        }
                    }
                } else if clip.primaryType == "Html" || clip.primaryType == "Rtf" {
                    smartActionChip("Plain text", symbol: "text.alignleft") {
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
                    .font(.caption.weight(.semibold))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.caption.weight(.semibold))
                    .lineLimit(1)
            }
            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            .padding(.horizontal, 9)
            .padding(.vertical, 5)
            .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
            .overlay(Capsule().stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1))
        }
        .buttonStyle(MinimumTargetButtonStyle())
    }

    @ViewBuilder
    private func clipContextMenu(_ clip: ShelfClip, pasteItem: PasteItem, originOnline: Bool) -> some View {
        Button("Copy", systemImage: "doc.on.doc") {
            performCopy(clip, mode: .default)
        }
        if clip.primaryType == "Html" || clip.primaryType == "Rtf" || clip.primaryType == "Url" || clip.isCodeSnippet {
            Button("Copy plain text", systemImage: "text.alignleft") {
                performCopy(clip, mode: .plain)
            }
        }
        if clip.primaryType == "Url" && UniSyncURLCleaner.hasTrackingParameters(clip.previewText) {
            Button("Copy clean URL", systemImage: "sparkles") {
                performCopy(clip, mode: .cleanUrl)
            }
        }
        if clip.isAttachment && !clip.keptOffline {
            Button("Keep offline", systemImage: "arrow.down.to.line.circle") {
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

        if controller.spacesEnabled && !controller.workSafe &&
            (!clip.isBridged || clip.bridgedExpiresAtMs != nil) {
            Divider()
            if clip.spaceId != .work {
                Button("Move to Work", systemImage: "briefcase.fill") {
                    Task {
                        _ = await controller.performClipAction(.moveSpace, itemId: clip.id, spaceId: .work)
                        store.refresh()
                    }
                }
            }
            if clip.spaceId != .personal {
                Button("Move to Personal", systemImage: "person.fill") {
                    Task {
                        _ = await controller.performClipAction(.moveSpace, itemId: clip.id, spaceId: .personal)
                        store.refresh()
                    }
                }
            }
                let target: ShelfSpaceId = clip.spaceId == .work ? .personal : .work
                Button("Share once with \(target.title) for 15 min", systemImage: "arrow.left.arrow.right") {
                    Task {
                        _ = await controller.performClipAction(.bridgeSpace, itemId: clip.id, spaceId: target, ttlSecs: 900)
                        store.refresh()
                    }
                }
        }

        let onlineRemotePeers = controller.personalDevices.filter { !$0.isSelf && $0.online }
        if !onlineRemotePeers.isEmpty {
            let isAttachment = clip.primaryType == "Image" || clip.primaryType == "File"
            Menu {
                if isAttachment {
                    Section("Syncs clipboard history and preview only. Use Share to send the full original.") {
                        ForEach(onlineRemotePeers) { peer in
                            Button(peer.displayName, systemImage: peer.platformSymbol) {
                                Task {
                                    _ = await controller.performClipAction(.syncToPeer, itemId: clip.id, peerDeviceId: peer.deviceId)
                                    store.refresh()
                                }
                            }
                        }
                    }
                } else {
                    ForEach(onlineRemotePeers) { peer in
                        Button(peer.displayName, systemImage: peer.platformSymbol) {
                            Task {
                                _ = await controller.performClipAction(.syncToPeer, itemId: clip.id, peerDeviceId: peer.deviceId)
                                store.refresh()
                            }
                        }
                    }
                }
            } label: {
                Label(
                    isAttachment ? "Sync to device (history only)" : "Sync to device",
                    systemImage: "arrow.triangle.2.circlepath"
                )
            }
        }

        Divider()

        Button("Show details", systemImage: "info.circle") {
            detailItem = pasteItem
        }
        Button("Share", systemImage: "square.and.arrow.up") {
            shareItem = pasteItem
        }
        Button("Select", systemImage: "checkmark.circle") {
            controller.isSelectionMode = true
            controller.toggleSelection(clipId: clip.id)
        }
        Button("Delete", systemImage: "trash", role: clip.isPinned ? nil : .destructive) {
            requestDelete([clip.id])
        }
    }

    // MARK: - Isolated Team Inbox Content

    @ViewBuilder
    private var teamInboxContent: some View {
        ContentUnavailableView {
            Label("Team inbox", systemImage: "tray.full")
        } description: {
            Text("Review shared clips in team inbox and choose what to copy or save.").foregroundStyle(.secondaryText)
        } actions: {
            NavigationLink {
                TeamInboxView().navigationTitle("Team inbox")
            } label: {
                Text("Open team inbox")
            }
            .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
        }
    }

    // MARK: - Copy & Store Bridge Helpers

    /// A pinned clip was kept on purpose, so ask first.
    private func requestDelete(_ ids: [String]) {
        let pinned = controller.items.contains { ids.contains($0.id) && $0.isPinned }
            || store.items.contains { $0.pinned && ids.contains($0.id.uuidString.lowercased()) }
        if pinned {
            pinnedDeletion = ids
        } else {
            deleteClips(ids)
        }
    }

    private func deleteClips(_ ids: [String]) {
        let localOnly = store.localOnlyDeletes
        Task {
            if let result = await controller.performClipAction(.delete, itemIds: ids, localOnly: localOnly), result.ok {
                store.purgeMaterializedClips(Set(result.itemIds.compactMap(UUID.init(uuidString:))))
                controller.clearSelection()
            }
            store.refresh()
        }
    }

    private func resolvedPasteItem(for clip: ShelfClip) -> PasteItem {
        if let uuid = UUID(uuidString: clip.id),
           let existing = store.items.first(where: { $0.id == uuid }) {
            return existing
        }
        return clip.toPasteItem()
    }

    private func performCopy(_ clip: ShelfClip, mode: ShelfCopyMode, burnOtp: Bool = false) {
        let pasteItem = resolvedPasteItem(for: clip)
        let shouldBurn = clip.isOtp && (burnOtp || store.otpConfig.burnAfterPaste)
        guard !controller.copying.contains(clip.id) else { return }
        store.startCopy { store, _ in
            _ = await controller.copyToClipboard(clip, mode: mode, burnOtp: shouldBurn) { response in
                var expiration = clip.expiresAt
                do {
                    if expiration == nil { expiration = try await store.clipboardExpiration(of: pasteItem) }
                    try await store.requireVisible(pasteItem.id)
                } catch { return false }
                guard controller.isVisible(clip) else { return false }
                if mode == .default && clip.isAttachment {
                    store.copy(pasteItem)
                    return true
                }
                #if canImport(UIKit)
                guard !response.text.isEmpty else { return false }
                guard store.writePreparedText(
                    response.text,
                    html: response.clipboardHTML(for: mode, isOtp: clip.isOtp),
                    expirationDate: expiration,
                    toastMessage: nil,
                    promoteItemID: nil
                ) else { return false }
                if !shouldBurn { store.showToast(mode.toastLabel, symbol: "doc.on.doc.fill", kind: .success) }
                return true
                #else
                return false
                #endif
            }
            store.refresh()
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
                .font(.caption.weight(.semibold))
                .accessibilityHidden(true)
            Text(isBridged ? "\(space.title) · Shared once" : space.title)
                .font(.caption.weight(.semibold))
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

    var body: some View {
        NavigationStack {
            List {
                // Default Tab
                TitledSection("Default tab") {
                    Picker(
                        "Open Quick Shelf on",
                        selection: Binding(
                            get: { controller.prefs.defaultTab },
                            set: { next in
                                Task { await controller.setDefaultTab(next) }
                            }
                        )
                    ) {
                        Text("All clips").tag("all")
                        Text("Pinned").tag("pinned")
                        if controller.showTeamTab {
                            Text("Team inbox").tag("team")
                        }
                        ForEach(controller.allManageableDeviceTabs) { tab in
                            Text(tab.isTeam ? "\(tab.displayName) (\(tab.teamName ?? "Team"))" : tab.displayName)
                                .tag(tab.deviceId)
                        }
                    }
                    .tint(appearance.accent.fg(for: effectiveScheme))
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Visible Device Tabs (Reorder / Pin / Tint / Rename / Hide)
                Section {
                    if controller.visibleDeviceTabs.isEmpty {
                        Text("No visible device tabs in the current space.")
                            .font(.footnote)
                            .foregroundStyle(.secondaryText)
                    } else {
                        ForEach(Array(controller.visibleDeviceTabs.enumerated()), id: \.element.id) { index, tab in
                            visibleTabPreferenceRow(tab, index: index, total: controller.visibleDeviceTabs.count)
                        }
                        .onMove { source, destination in
                            Task { await controller.moveVisibleTab(from: source, to: destination) }
                        }
                    }
                } header: {
                    Text("Visible device tabs").foregroundStyle(.secondaryText)
                } footer: {
                    Text("Pin favorite devices to keep them first, reorder tabs, assign hardware tints, or hide tabs you rarely filter.").foregroundStyle(.secondaryText)
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Hidden Device Tabs
                if !controller.hiddenDeviceTabs.isEmpty {
                    TitledSection("Hidden tabs") {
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
                                        .foregroundStyle(.secondaryText)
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
                    TitledSection("Connected · No clips yet") {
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
                                        .foregroundStyle(.secondaryText)
                                }
                                Spacer()
                                Button(desc.isPinnedTab ? "Unpin" : "Pin") {
                                    Task { await controller.togglePinDeviceTab(deviceId: desc.deviceId, currentlyPinned: desc.isPinnedTab) }
                                }
                                .font(.caption.weight(.semibold))
                                .buttonStyle(.bordered)
                            }
                            .contentShape(Rectangle())
                            .onTapGesture { onSelectDeviceTab(desc.deviceId) }
                            .accessibilityAction(named: "Open") { onSelectDeviceTab(desc.deviceId) }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                // Archived Devices (Desktop Overflow Parity)
                if !controller.archivedDevices.isEmpty {
                    Section {
                        DisclosureGroup("Archived devices (\(controller.archivedDevices.count))", isExpanded: $showingArchived) {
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
                                                .foregroundStyle(.secondaryText)
                                        }
                                        Spacer()
                                        Image(systemName: "chevron.right")
                                            .font(.caption)
                                            .foregroundStyle(.secondaryText)
                                    }
                                }
                            }
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                // Spaces Scope & Visibility Controls
                TitledSection("Spaces and visibility") {
                    if let error = controller.errorMessage {
                        Text(error).foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    }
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
                            "Work Safe (lock Personal)",
                            isOn: Binding(
                                get: { controller.workSafe },
                                set: { enabled in
                                    Task { await OwnerCheck.setWorkSafe(enabled, on: controller) }
                                }
                            )
                        )
                        .tint(UniSyncTokens.color("signal.work", effectiveScheme))

                        Toggle(
                            "Ask for Face ID or passcode to unlock",
                            isOn: Binding(
                                get: { controller.spaces.requireBiometricPersonalUnlock },
                                set: { required in Task { await controller.setUnlockCheck(required) } }
                            )
                        )
                        .tint(appearance.accent.solid(for: effectiveScheme))
                        .disabled(controller.workSafe)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))

                // Reset Preferences
                Section {
                    Button(role: .destructive) {
                        confirmResetAll = true
                    } label: {
                        Label("Reset all tab preferences", systemImage: "arrow.counterclockwise")
                    }
                    .disabled(controller.isSavingPrefs)
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }
            .listStyle(.insetGrouped)
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("Shelf tabs and Spaces")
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
                Button("Reset preferences", role: .destructive) {
                    Task { await controller.resetPreferences(deviceId: nil) }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Clears custom aliases, pinned tabs, tab order, hidden tabs, and resets the default tab to All clips.")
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
                    .foregroundStyle(.secondaryText)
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
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .tint(tab.isPinnedTab ? UniSyncTokens.color("signal.amber", effectiveScheme) : UniSyncTokens.color("text.secondary", effectiveScheme))

                Button {
                    onBeginRename(tab)
                } label: {
                    Label("Rename", systemImage: "pencil")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)

                Button {
                    Task { await controller.setDeviceTabHidden(deviceId: tab.deviceId, hidden: true) }
                } label: {
                    Label("Hide", systemImage: "eye.slash")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)

                Spacer(minLength: 0)

                Button {
                    Task { await controller.moveTab(deviceId: tab.deviceId, direction: -1) }
                } label: {
                    Image(systemName: "arrow.up")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .disabled(index == 0)
                .accessibilityLabel("Move \(tab.displayName) up")

                Button {
                    Task { await controller.moveTab(deviceId: tab.deviceId, direction: 1) }
                } label: {
                    Image(systemName: "arrow.down")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .disabled(index >= total - 1)
                .accessibilityLabel("Move \(tab.displayName) down")
            }

            Text("Color")
                .font(.caption)
                .foregroundStyle(.secondaryText)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 44), spacing: 0)], spacing: 0) {
                ForEach(0..<8, id: \.self) { slot in
                    let swatch = UniSyncTokens.color("deviceTint.slot\(slot)", effectiveScheme)
                    let active = tab.normalizedColorSlot == slot
                    Button {
                        Task { await controller.setDeviceTint(deviceId: tab.deviceId, colorSlot: slot) }
                    } label: {
                        Circle()
                            .fill(swatch)
                            .frame(width: 26, height: 26)
                            .overlay {
                                if active {
                                    Circle()
                                        .stroke(UniSyncTokens.color("text.primary", effectiveScheme), lineWidth: 2)
                                        .padding(-3)
                                }
                            }
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Color \(slot + 1) of 8 for \(tab.displayName)")
                    .accessibilityAddTraits(active ? .isSelected : [])
                }
            }
        }
        .padding(.vertical, 4)
    }
}
