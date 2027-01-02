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
    @AppStorage("onboarding.complete") private var onboardingComplete = false
    @AppStorage("workspace.contentHidden") private var contentHidden = false
    @State private var upgradeGuide: UpgradeGuide?
    @State private var checkedUpgradeGuide = false
    @AppStorage("updates.dismissedVersion") private var dismissedVersion = ""
    @Environment(\.scenePhase) private var scenePhase
    @State private var keyboardVisible = false
    @State private var dockHeight: CGFloat = 0
    @State private var navigation = DockNavigation()
    @State private var pendingPanel: DockNavigation.Panel?
    @State private var pendingTool: WorkspaceTool?
    @ObservedObject private var shortcuts = WorkspaceShortcuts.shared
    @State private var workspacePath: [WorkspaceTool] = []
    @State private var incomingPairing: NativeNearbyPairing?
    @State private var pairingHold = NearbyPairingHold()
    @State private var alertMessage: String?
    #if DEBUG && targetEnvironment(simulator)
    @State private var seededUITestClipboard = false
    @State private var wasInBackground = false
    #endif

    var body: some View {
        let effectiveScheme = appearance.effectiveScheme(for: scheme)
        // A sheet would open above the cover, so a shortcut waits until content is shown again.
        let requestedTool = onboardingComplete && store.nativeReady && scenePhase == .active && !contentHidden ? shortcuts.request : nil
        let canShowGuide = pendingPanel == nil && navigation.panel == nil && scenePhase == .active && incomingPairing == nil && store.nearbyPairing?.incoming != true && store.pairingRequest == nil
            && store.message == nil && alertMessage == nil

        VStack(spacing: 0) {
            notices(effectiveScheme)
            tabs
        }
        .onChange(of: navigation.tab) {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        }
        .overlay(alignment: .bottom) {
            if !keyboardVisible {
                FloatingDock(navigation: $navigation)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { dockHeight = $0 }
                    // Keep the dock out of the accessibility tree until we know which surface is active.
                    .accessibilityHidden(!checkedUpgradeGuide || upgradeGuide != nil || contentHidden)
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
            if phase == .background { wasInBackground = true }
            if phase == .active { seedUITestClipboard() }
        }
        #endif
        .sensoryFeedback(.selection, trigger: navigation.tab)
        // One panel can replace another. The path then belongs to the new panel.
        .sheet(item: $navigation.panel, onDismiss: {
            guard navigation.panel == nil else { return }
            workspacePath = []
            releaseHeldPairing()
        }) { panel in
            Group {
                switch panel {
                case .circle:
                    CirclePairingView().presentationDragIndicator(.visible)
                case .shelf:
                    WorkspaceHome(path: $workspacePath)
                        .presentationDetents([.large])
                        .presentationDragIndicator(.visible)
                }
            }
            .modifier(ToastOverlay(clearance: 16))
            .tint(appearance.accent.fg(for: effectiveScheme))
            .modifier(pairingAlert(inPanel: true))
            .modifier(pairingConfirmation(inPanel: true))
            .alert("UniSync", isPresented: Binding(
                get: { store.message != nil && shownPairing == nil },
                set: { if !$0 { store.message = nil } }
            )) { Button("OK") { store.message = nil } }
            message: { Text(store.message ?? "") }
        }
        .onChange(of: store.movingFiles, initial: true) { _, moving in
            UIApplication.shared.isIdleTimerDisabled = moving
        }
        .onChange(of: store.showCircle, initial: true) { _, show in
            if show {
                navigation.open(.circle)
                store.showCircle = false
            }
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .labeledContentStyle(ThemedLabeledContentStyle())
        .tint(appearance.accent.fg(for: effectiveScheme))
        .onChange(of: onboardingComplete && store.nativeReady && scenePhase == .active, initial: true) { _, ready in
            #if !UNISYNC_APP_STORE
            if ready { store.checkForUpdates(automatic: true) }
            #endif
        }
        // A newer request cancels the one that is still waiting.
        .task(id: requestedTool) {
            guard let tool = await WorkspaceShortcuts.whenScreenSettles(requestedTool) else { return }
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
            incomingPairing = prompt.flatMap { $0.needsAnswer() ? $0 : nil }
        }
        .onChange(of: store.pendingTeamInvite, initial: true) { _, invite in
            if invite != nil { pairingHold.teamInviteOpened(over: incomingPairing) }
        }
        // Back from Team leaves More open. Opening another page never shortens the path.
        .onChange(of: workspacePath) { old, new in
            if new.count < old.count { releaseHeldPairing() }
        }
        .modifier(ToastOverlay())
        .overlay {
            if store.movingProfile {
                ProgressView("Moving your clips to shared storage…")
                    .controlSize(.large)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            }
        }
        .fullScreenCover(isPresented: Binding(
            get: { !onboardingComplete }, set: { if !$0 { onboardingComplete = true } }
        ), onDismiss: {
            if let pendingPanel {
                navigation.open(pendingPanel)
                if let pendingTool { workspacePath = [pendingTool] }
                self.pendingPanel = nil
                pendingTool = nil
            }
        }) {
            OnboardingView { destination in
                switch destination {
                case .personal: pendingPanel = .circle
                case .teams:
                    pendingPanel = .shelf
                    pendingTool = .members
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
        // The cover disables everything here, including OK, so a message waits until content is shown again.
        .alert("UniSync", isPresented: Binding(
            get: { navigation.panel == nil && alertMessage != nil && upgradeGuide == nil && shownPairing == nil && !contentHidden },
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

    private var shownPairing: NativeNearbyPairing? { pairingHold.shown(incomingPairing, contentHidden: contentHidden) }

    /// The request can have ended while it waited, so the engine is asked before the question is shown again.
    private func releaseHeldPairing() {
        let hold = pairingHold
        guard hold.heldID != nil else { return }
        Task {
            let open = await store.readNearbyPairing()
            guard pairingHold.release(hold) else { return }
            incomingPairing = open.flatMap { $0.needsAnswer() ? $0 : nil }
        }
    }

    private func pairingAlert(inPanel: Bool) -> NearbyPairingAlert {
        let ownsPrompt = inPanel ? navigation.panel != nil : navigation.panel == nil
        return NearbyPairingAlert(prompt: ownsPrompt && upgradeGuide == nil ? shownPairing : nil) { prompt, choice in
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
            request: ownsRequest && onboardingComplete && upgradeGuide == nil && !contentHidden ? store.pairingRequest : nil)
    }

    #if DEBUG && targetEnvironment(simulator)
    private func seedUITestClipboard() {
        let environment = ProcessInfo.processInfo.environment
        guard environment["UNISYNC_LOOPBACK_ONLY"] == "1",
              environment["UNISYNC_DISABLE_MDNS"] == "1",
              environment["UNISYNC_DISABLE_IROH"] == "1" else { return }
        // Stands in for the Shortcuts app, which UI tests cannot drive.
        if contentHidden, let tool = environment["UNISYNC_UI_TEST_SHORTCUT_WHILE_HIDDEN"] {
            shortcuts.request = WorkspaceTool(rawValue: tool)
        }
        if wasInBackground, store.uiTestPairing == nil, let name = environment["UNISYNC_UI_TEST_NEARBY_PAIRING"] {
            store.uiTestPairing = NativeNearbyPairing(
                request_id: UUID().uuidString, device_name: name, platform: "macOS", verification_code: "123456",
                incoming: true, approved: nil, expires_at_ms: UInt64(Date().addingTimeInterval(120).timeIntervalSince1970 * 1000))
        }
        guard !seededUITestClipboard else { return }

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

    /// Unselected tabs keep their state but leave the screen, so VoiceOver, Switch Control and the keyboard
    /// cannot reach them. `accessibilityHidden` does not do that for a NavigationStack.
    private var tabs: some View {
        TabView(selection: shownTab) {
            ForEach(DockTab.allCases) { tab in
                destination(tab)
                    .background(DockClearance(height: keyboardVisible ? 0 : dockHeight))
                    .environment(\.dockTabIsActive, navigation.tab == tab)
                    .toolbar(.hidden, for: .tabBar)
                    .tag(Optional(tab))
            }
            // Shown while content is hidden, so nothing private stays reachable behind the cover.
            Color.clear
                .toolbar(.hidden, for: .tabBar)
                .tag(DockTab?.none)
        }
    }

    /// Strips above every tab: a pairing that waits for the other device, and an available update.
    @ViewBuilder private func notices(_ colors: ColorScheme) -> some View {
        if navigation.panel == nil, let prompt = store.nearbyPairing, prompt.incoming, prompt.isWaitingForOtherDevice {
            NearbyApprovalNotice(prompt: prompt)
                .padding(.horizontal)
                .frame(minHeight: 44)
                .floatingSurface(Rectangle(), scheme: colors)
        }
        if navigation.tab != .settings, let update = store.updateInfo, update.update_available,
           update.latest_version != dismissedVersion {
            let title = Text("UniSync v\(update.latest_version) available").font(.subheadline)
            let actions = HStack(spacing: 16) {
                Button("Review") { navigation.tab = .settings }.frame(minHeight: 44)
                Button("Not now") { dismissedVersion = update.latest_version }.frame(minHeight: 44)
            }
            ViewThatFits(in: .horizontal) {
                HStack {
                    title
                    Spacer()
                    actions
                }
                VStack(alignment: .leading, spacing: 0) {
                    title
                    actions
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal)
            .frame(minHeight: 44)
            .floatingSurface(Rectangle(), scheme: colors)
        }
    }

    /// The dock is the only thing that changes tabs.
    private var shownTab: Binding<DockTab?> {
        Binding(get: { contentHidden ? nil : navigation.tab }, set: { _ in })
    }

    @ViewBuilder private func destination(_ tab: DockTab) -> some View {
        switch tab {
        case .clips: ClipboardFeedView()
        case .codes: VerificationCodesView()
        case .transfers: SendFilesView()
        case .settings: SettingsView()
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
            Button("Send to them in a team instead") { respond(prompt, .teams) }
            Button("Deny", role: .cancel) { respond(prompt, .deny) }
        } message: { prompt in
            if prompt.verification_code.isEmpty {
                Text("\(prompt.platform) · Only pair a device you own. It used your PIN or QR code and wants to join.")
            } else {
                Text("\(prompt.platform) · Only pair a device you own. Check both screens for code \(prompt.verification_code).")
            }
        }
    }
}
