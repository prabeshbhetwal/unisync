import SwiftUI
import UIKit
#if DEBUG && targetEnvironment(simulator)
import UniformTypeIdentifiers
#endif

extension EnvironmentValues {
    @Entry var dockTabIsActive = true
}

struct RootTabView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AppStorage("onboarding.complete") private var onboardingComplete = false
    @AppStorage("workspace.remoteArrivals") private var remoteArrivals = true
    @State private var upgradeGuide: UpgradeGuide?
    @State private var checkedUpgradeGuide = false
    @AppStorage("updates.dismissedVersion") private var dismissedVersion = ""
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.displayScale) private var displayScale
    @State private var keyboardVisible = false
    @State private var navigation = DockNavigation()
    @State private var pendingPanel: DockNavigation.Panel?
    @State private var visited: Set<DockTab> = [.clips]
    @ObservedObject private var shortcuts = WorkspaceShortcuts.shared
    @State private var workspacePath: [WorkspaceTool] = []
    @State private var incomingPairing: NativeNearbyPairing?
    @State private var alertMessage: String?
    #if DEBUG && targetEnvironment(simulator)
    @State private var seededUITestClipboard = false
    #endif

    var body: some View {
        let effectiveScheme = appearance.effectiveScheme(for: scheme)
        let canShowGuide = pendingPanel == nil && navigation.panel == nil && scenePhase == .active && incomingPairing == nil && store.nearbyPairing?.incoming != true && store.pairingRequest == nil
            && store.message == nil && alertMessage == nil

        ZStack {
            ForEach(DockTab.allCases) { tab in
                if visited.contains(tab) || navigation.tab == tab {
                    destination(tab)
                        .environment(\.dockTabIsActive, navigation.tab == tab)
                        .opacity(navigation.tab == tab ? 1 : 0)
                        .allowsHitTesting(navigation.tab == tab)
                        .accessibilityHidden(navigation.tab != tab)
                }
            }
        }
        .onChange(of: navigation.tab) { _, tab in
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            visited.insert(tab)
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !keyboardVisible {
                dock
                    // Keep the dock out of the accessibility tree until we know which surface is active.
                    .accessibilityHidden(!checkedUpgradeGuide || upgradeGuide != nil)
                    .transition(.identity)
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            keyboardVisible = true
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidHideNotification)) { _ in
            keyboardVisible = false
        }
        #if DEBUG && targetEnvironment(simulator)
        .onChange(of: scenePhase, initial: true) { _, phase in
            if phase == .active { seedUITestClipboard() }
        }
        #endif
        .sensoryFeedback(.selection, trigger: navigation.tab)
        .sheet(item: $navigation.panel, onDismiss: { workspacePath = [] }) { panel in
            Group {
                switch panel {
                case .circle:
                    CirclePairingView().presentationDragIndicator(.visible)
                case .shelf:
                    WorkspaceHome(path: $workspacePath)
                        .presentationDetents([.medium, .large])
                        .presentationDragIndicator(.visible)
                }
            }
            .tint(appearance.accent.fg(for: effectiveScheme))
            .modifier(pairingAlert(inPanel: true))
            .modifier(pairingConfirmation(inPanel: true))
            .alert("UniSync", isPresented: Binding(
                get: { store.message != nil && incomingPairing == nil },
                set: { if !$0 { store.message = nil } }
            )) { Button("OK") { store.message = nil } }
            message: { Text(store.message ?? "") }
        }
        .onChange(of: store.showCircle, initial: true) { _, show in
            if show {
                navigation.open(.circle)
                store.showCircle = false
            }
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .tint(appearance.accent.fg(for: effectiveScheme))
        .onChange(of: onboardingComplete && store.nativeReady && scenePhase == .active, initial: true) { _, ready in
            if ready { store.checkForUpdates(automatic: true) }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if navigation.tab != .settings, let update = store.updateInfo, update.update_available,
               update.latest_version != dismissedVersion {
                HStack {
                    Text("UniSync v\(update.latest_version) available")
                        .font(.subheadline)
                    Spacer()
                    Button("Review") { navigation.tab = .settings }
                    Button("Not now") { dismissedVersion = update.latest_version }
                }
                .padding(.horizontal)
                .frame(minHeight: 44)
                .background(.thinMaterial)
            }
        }
        .onChange(of: onboardingComplete && store.nativeReady && scenePhase == .active ? shortcuts.request : nil, initial: true) { _, tool in
            guard let tool else { return }
            navigation.open(.shelf)
            workspacePath = [tool]
            shortcuts.request = nil
        }
        .onChange(of: store.requestedTab, initial: true) { _, target in
            guard let target else { return }
            navigation.tab = target
            store.requestedTab = nil
        }
        .onChange(of: store.nearbyPairing, initial: true) { _, prompt in
            incomingPairing = prompt?.incoming == true ? prompt : nil
        }
        .overlay(alignment: .top) {
            VStack(spacing: 8) {
                if remoteArrivals, let arrival = store.arrival {
                    ToastBanner(
                        text: "From \(arrival.item.sourceDevice) · \(arrival.item.type.title)",
                        symbol: "arrow.down.circle.fill",
                        kind: .info,
                        actionTitle: "Copy",
                        action: {
                            store.copy(arrival.item)
                            store.dismissArrival()
                        },
                        onDismiss: { store.dismissArrival() }
                    )
                    .transition(reduceMotion ? .opacity : .move(edge: .top).combined(with: .opacity))
                }
                if let deletion = store.visibleDeleteToast {
                    ToastBanner(
                        text: "Item removed · Undo available",
                        symbol: "trash.slash",
                        kind: .warning,
                        actionTitle: "Undo",
                        action: { store.undo(deletion) },
                        onDismiss: { store.dismissDeleteToast() }
                    )
                    .transition(reduceMotion ? .opacity : .move(edge: .top).combined(with: .opacity))
                }
                if let toast = store.statusToast {
                    ToastBanner(
                        text: toast.text,
                        symbol: toast.symbol,
                        kind: toast.kind,
                        actionTitle: nil,
                        action: nil,
                        onDismiss: { store.dismissStatusToast() }
                    )
                    .transition(reduceMotion ? .opacity : .move(edge: .top).combined(with: .opacity))
                }
            }
            .padding(.top, 8)
            .animation(reduceMotion ? nil : .spring(duration: 0.28, bounce: 0.15), value: store.arrival?.id)
            .animation(reduceMotion ? nil : .spring(duration: 0.28, bounce: 0.15), value: store.visibleDeleteToast?.id)
            .animation(reduceMotion ? nil : .spring(duration: 0.28, bounce: 0.15), value: store.statusToast?.id)
        }
        .fullScreenCover(isPresented: Binding(
            get: { !onboardingComplete }, set: { if !$0 { onboardingComplete = true } }
        ), onDismiss: {
            if let pendingPanel {
                navigation.open(pendingPanel)
                self.pendingPanel = nil
            }
        }) {
            OnboardingView { destination in
                switch destination {
                case .personal: pendingPanel = .circle
                case .teams: pendingPanel = .shelf
                case .local: navigation.tab = .clips
                }
                onboardingComplete = true
            }
            .tint(appearance.accent.fg(for: effectiveScheme))
        }
        .onChange(of: canShowGuide || !onboardingComplete, initial: true) { _, ready in
            guard ready, upgradeGuide == nil else { return }
            upgradeGuide = UpgradeGuide.take(
                installed: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String,
                onboardingComplete: onboardingComplete,
                deferUntilPresented: true
            )
            checkedUpgradeGuide = true
        }
        .sheet(item: $upgradeGuide) { guide in
            UpgradeGuideView(guide: guide) { navigation.tab = .settings }
                .onAppear { guide.markPresented() }
                .tint(appearance.accent.fg(for: effectiveScheme))
        }
        .onChange(of: store.message, initial: true) { _, message in
            alertMessage = message
        }
        .alert("UniSync", isPresented: Binding(
            get: { navigation.panel == nil && alertMessage != nil && upgradeGuide == nil && incomingPairing == nil },
            set: { presented in
                if !presented, navigation.panel == nil {
                    alertMessage = nil
                    store.message = nil
                }
            }
        )) {
            Button("OK") {
                alertMessage = nil
                store.message = nil
            }
        } message: {
            Text(alertMessage ?? "")
        }
        .modifier(pairingAlert(inPanel: false))
        .modifier(pairingConfirmation(inPanel: false))
        .sensoryFeedback(.success, trigger: store.hapticSuccessCount)
        .sensoryFeedback(.selection, trigger: store.hapticSelectionCount)
        .sensoryFeedback(.warning, trigger: store.hapticWarningCount)
    }

    private func pairingAlert(inPanel: Bool) -> NearbyPairingAlert {
        let ownsPrompt = inPanel ? navigation.panel != nil : navigation.panel == nil
        return NearbyPairingAlert(prompt: ownsPrompt && upgradeGuide == nil ? incomingPairing : nil) { prompt, choice in
            guard incomingPairing == prompt else { return }
            incomingPairing = nil
            store.respondToNearbyPairing(prompt, approve: choice == .approve)
            if choice == .teams {
                navigation.open(.shelf)
                workspacePath = [.members]
                store.showToast("Tap Join team, then choose a nearby device.",
                                symbol: "person.3", kind: .info, duration: .seconds(7))
            }
        }
    }

    private func pairingConfirmation(inPanel: Bool) -> PairingConfirmation {
        let ownsRequest = inPanel == (navigation.panel != nil)
        return PairingConfirmation(
            request: ownsRequest && onboardingComplete && upgradeGuide == nil ? store.pairingRequest : nil)
    }

    #if DEBUG && targetEnvironment(simulator)
    private func seedUITestClipboard() {
        let environment = ProcessInfo.processInfo.environment
        guard !seededUITestClipboard,
              environment["UNISYNC_LOOPBACK_ONLY"] == "1",
              environment["UNISYNC_DISABLE_MDNS"] == "1",
              environment["UNISYNC_DISABLE_IROH"] == "1" else { return }

        let item: [String: Any]
        if let text = environment["UNISYNC_UI_TEST_CLIPBOARD_TEXT"], !text.isEmpty {
            item = [UTType.utf8PlainText.identifier: text]
        } else if let text = environment["UNISYNC_UI_TEST_CLIPBOARD_IMAGE_TEXT"], !text.isEmpty {
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let size = CGSize(width: 1600, height: 500)
            let png = UIGraphicsImageRenderer(size: size, format: format).pngData { context in
                UIColor.white.setFill()
                context.fill(CGRect(origin: .zero, size: size))
                (text as NSString).draw(at: CGPoint(x: 100, y: 100), withAttributes: [
                    .font: UIFont.systemFont(ofSize: 96),
                    .foregroundColor: UIColor.black,
                ])
            }
            item = [UTType.png.identifier: png]
        } else {
            return
        }

        seededUITestClipboard = true
        UIPasteboard.general.setItems([item], options: [.localOnly: true])
    }
    #endif

    @ViewBuilder private func destination(_ tab: DockTab) -> some View {
        switch tab {
        case .clips: ClipboardFeedView()
        case .codes: VerificationCodesView()
        case .transfers: SendFilesView()
        case .settings: SettingsView()
        }
    }

    private var dock: some View {
        let colors = appearance.effectiveScheme(for: scheme)
        let pill = appearance.accent.activeDockPill(for: colors)
        let pending = store.workspaceSummary?.pending ?? 0
        return HStack(spacing: 2) {
            ForEach(DockTab.allCases) { tab in
                let active = tab == navigation.tab
                let badge = tab == .clips ? store.pendingClipboardBadgeCount :
                    (tab == .transfers ? store.pendingTransferBadgeCount : 0)
                Button {
                    navigation.tab = tab
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: tab.symbol)
                            .overlay(alignment: .topTrailing) {
                                if badge > 0 {
                                    Circle().fill(active ? pill.foreground : appearance.accent.fg(for: colors)).frame(width: 7, height: 7).offset(x: 4, y: -3)
                                }
                            }
                        if active {
                            Text(tab.rawValue).font(.subheadline.weight(.semibold))
                                .lineLimit(1).minimumScaleFactor(0.75)
                        }
                    }
                    .frame(minWidth: 44, minHeight: 46)
                    .padding(.horizontal, active ? 8 : 0)
                    .background(active ? pill.background : .clear, in: Capsule())
                    .foregroundStyle(active ? AnyShapeStyle(pill.foreground) : AnyShapeStyle(.secondary))
                    .contentShape(Capsule())
                }
                .accessibilityIdentifier("dock.\(tab.rawValue)")
                .accessibilityLabel(tab.rawValue)
                .accessibilityValue(badge > 0 ? "\(badge) pending" : "")
                .accessibilityAddTraits(active ? .isSelected : [])
            }
            Divider().frame(height: 20)
            Button { navigation.open(.shelf) } label: {
                Image(systemName: "chevron.up").fontWeight(.semibold)
                    .frame(width: 44, height: 46).contentShape(Rectangle())
                    .overlay(alignment: .topTrailing) {
                        if pending > 0 {
                            Circle().fill(.tint).frame(width: 7, height: 7).padding(7)
                        }
                    }
            }
            .accessibilityIdentifier("dock.shelf")
            .accessibilityLabel("Quick Shelf")
            .accessibilityValue(pending > 0 ? "\(pending) pending" : "")
        }
        .buttonStyle(.plain)
        .padding(5)
        .background {
            if reduceTransparency {
                Capsule().fill(UniSyncTokens.color("surface.floating", colors))
                    .background(UniSyncTokens.color("surface.raised", colors), in: Capsule())
            } else {
                Capsule().fill(.ultraThinMaterial)
            }
        }
        .overlay { Capsule().strokeBorder(UniSyncTokens.color("border.default", colors), lineWidth: 1 / displayScale) }
        .padding(.horizontal, 12)
        .shadow(color: .black.opacity(0.12), radius: 12, y: 4)
        .animation(reduceMotion ? nil : .snappy(duration: 0.23), value: navigation.tab)
        .simultaneousGesture(DragGesture(minimumDistance: 14).onEnded {
            navigation.pullUp(distance: -$0.translation.height)
        })
        .padding(.vertical, 6)
    }
}

private struct VerificationCodesView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @EnvironmentObject private var store: UniSyncStore
    @State private var detail: PasteItem?

    var body: some View {
        NavigationStack {
            List {
                ForEach(store.activeOtps) { item in
                    OtpSmartCard(
                        item: item, masked: store.isOtpMasked(item),
                        receiptState: store.deliveryReceiptState(for: item),
                        receiptEntries: store.peerReceiptBreakdown(for: item),
                        onToggleMask: { store.toggleRevealOtp(item) },
                        onCopy: { store.copyOtp(item) }, onBurn: { store.burnOtp(item) },
                        onAutoFillAndBurn: { store.copyAndBurnOtp(item) },
                        onDismissNotOtp: { store.dismissOtp(item, suppressSender: true) },
                        onInspectReceipt: { store.refreshDeliveryStatus(for: item.id) },
                        onOpenDetails: { detail = item })
                        .listRowBackground(Color.clear).listRowSeparator(.hidden)
                }
            }
            .accessibilityIdentifier("codes.list")
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", appearance.effectiveScheme(for: scheme)))
            .overlay {
                if store.activeOtps.isEmpty {
                    ContentUnavailableView("No active codes", systemImage: "key",
                        description: Text("Capture a code with Shortcuts or set up email in Settings."))
                }
            }
            .navigationTitle("Codes")
            .sheet(item: $detail) { PasteDetailSheet(item: $0) }
            .onChange(of: store.activeOtps.map(\.id)) { _, ids in
                if let detail, !ids.contains(detail.id) { self.detail = nil }
            }
        }
    }
}

private struct NearbyPairingAlert: ViewModifier {
    enum Choice { case approve, teams, deny }
    let prompt: NativeNearbyPairing?
    let respond: (NativeNearbyPairing, Choice) -> Void

    func body(content: Content) -> some View {
        // Only an explicit decision consumes a prompt. Dismissing its presenter must not lose it.
        content.alert("Share your clipboard history with \(prompt?.device_name ?? "nearby device")?",
                      isPresented: .constant(prompt != nil), presenting: prompt) { prompt in
            Button("Sync my own devices") { respond(prompt, .approve) }
            Button("Use Teams instead") { respond(prompt, .teams) }
            Button("Deny", role: .cancel) { respond(prompt, .deny) }
        } message: { prompt in
            Text("\(prompt.platform) · Only pair a device you own. Check both screens for code \(prompt.verification_code).")
        }
    }
}
