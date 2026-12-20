import SwiftUI

struct RootTabView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @AppStorage("onboarding.complete") private var onboardingComplete = false
    @AppStorage("workspace.remoteArrivals") private var remoteArrivals = true
    @State private var upgradeGuide: UpgradeGuide?
    @AppStorage("updates.dismissedVersion") private var dismissedVersion = ""
    @Environment(\.scenePhase) private var scenePhase
    @State private var tab = 0
    @ObservedObject private var shortcuts = WorkspaceShortcuts.shared
    @State private var workspacePath: [WorkspaceTool] = []
    @State private var incomingPairing: NativeNearbyPairing?
    @State private var alertMessage: String?

    var body: some View {
        let effectiveScheme = appearance.effectiveScheme(for: scheme)
        let canShowGuide = scenePhase == .active && incomingPairing == nil && store.nearbyPairing?.incoming != true
            && store.message == nil && alertMessage == nil

        TabView(selection: $tab) {
            ClipboardFeedView()
                .tabItem { Label("Clipboard", systemImage: "doc.on.clipboard") }
                .badge(store.pendingClipboardBadgeCount)
                .tag(0)
            SendFilesView()
                .tabItem { Label("Transfers", systemImage: "arrow.left.arrow.right") }
                .badge(store.pendingTransferBadgeCount)
                .tag(1)
            CirclePairingView()
                .tabItem { Label("Circle", systemImage: "laptopcomputer.and.iphone") }
                .tag(2)
            WorkspaceHome(path: $workspacePath)
                .tabItem { Label("Teams", systemImage: "person.3") }
                .badge(store.workspaceSummary?.pending ?? 0)
                .tag(4)
            SettingsView()
                .tabItem { Label("Settings", systemImage: "gearshape") }
                .tag(3)
        }
        .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
        .tint(appearance.accent.fg(for: effectiveScheme))
        .onChange(of: onboardingComplete && store.nativeReady && scenePhase == .active, initial: true) { _, ready in
            if ready { store.checkForUpdates(automatic: true) }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if tab != 3, let update = store.updateInfo, update.update_available,
               update.latest_version != dismissedVersion {
                HStack {
                    Text("UniSync v\(update.latest_version) available")
                        .font(.subheadline)
                    Spacer()
                    Button("Review") { tab = 3 }
                    Button("Not now") { dismissedVersion = update.latest_version }
                }
                .padding(.horizontal)
                .frame(minHeight: 44)
                .background(.thinMaterial)
            }
        }
        .onChange(of: onboardingComplete && store.nativeReady && scenePhase == .active ? shortcuts.request : nil, initial: true) { _, tool in
            guard let tool else { return }
            tab = 4
            workspacePath = [tool]
            shortcuts.request = nil
        }
        .onChange(of: store.requestedTab, initial: true) { _, target in
            guard let target else { return }
            tab = target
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
        .fullScreenCover(isPresented: Binding(get: { !onboardingComplete }, set: { if !$0 { onboardingComplete = true } })) {
            OnboardingView { destination in
                onboardingComplete = true
                switch destination {
                case .personal: tab = 2
                case .teams: tab = 4
                case .local: tab = 0
                }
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
        }
        .sheet(item: $upgradeGuide) { guide in
            UpgradeGuideView(guide: guide) { tab = 3 }
                .onAppear { guide.markPresented() }
                .tint(appearance.accent.fg(for: effectiveScheme))
        }
        .onChange(of: store.message, initial: true) { _, message in
            alertMessage = message
        }
        .alert("UniSync", isPresented: Binding(
            get: { alertMessage != nil && upgradeGuide == nil && incomingPairing == nil },
            set: { presented in
                if !presented {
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
        .alert("Share your clipboard history with \(incomingPairing?.device_name ?? "nearby device")?", isPresented: Binding(
            get: { incomingPairing != nil && upgradeGuide == nil },
            set: { if !$0 { incomingPairing = nil } }
        ), presenting: incomingPairing) { prompt in
            Button("Sync my own devices") { store.respondToNearbyPairing(prompt, approve: true) }
            Button("Use Teams instead") {
                store.respondToNearbyPairing(prompt, approve: false)
                tab = 4
                workspacePath = [.members]
                store.showToast("Tap Join team, then choose a nearby device.",
                                symbol: "person.3", kind: .info, duration: .seconds(7))
            }
            Button("Deny", role: .cancel) { store.respondToNearbyPairing(prompt, approve: false) }
        } message: { prompt in
            Text("\(prompt.platform) · Only pair a device you own. Check both screens for code \(prompt.verification_code).")
        }
        .sensoryFeedback(.success, trigger: store.hapticSuccessCount)
        .sensoryFeedback(.selection, trigger: store.hapticSelectionCount)
        .sensoryFeedback(.warning, trigger: store.hapticWarningCount)
    }
}
