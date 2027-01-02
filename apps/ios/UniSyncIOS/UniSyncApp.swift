import SwiftUI
#if DEBUG && targetEnvironment(simulator)
import UIKit
#endif

@main struct UniSyncApp: App {
    @UIApplicationDelegateAdaptor(UniSyncAppDelegate.self) private var appDelegate
    @Environment(\.scenePhase) private var scenePhase

    #if DEBUG && targetEnvironment(simulator)
    private let skipTestAnimations = ProcessInfo.processInfo.environment["UNISYNC_UI_TEST_SKIP_ANIMATIONS"] == "1"

    init() {
        if skipTestAnimations { UIView.setAnimationsEnabled(false) }
    }
    #endif

    var body: some Scene {
        WindowGroup {
            #if DEBUG && targetEnvironment(simulator)
            UniSyncScene(store: appDelegate.store)
                .transaction { transaction in
                    if skipTestAnimations { transaction.disablesAnimations = true }
                }
            #else
            UniSyncScene(store: appDelegate.store)
            #endif
        }
            .onChange(of: scenePhase, initial: true) { _, phase in
                appDelegate.store.handleScenePhase(phase)
            }
    }
}

private struct UniSyncScene: View {
    @StateObject private var appearance = UniSyncAppearance()
    @ObservedObject var store: UniSyncStore
    @State private var pendingIncomingURL: URL?
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var scheme
    @AppStorage("workspace.contentHidden") private var contentHidden = false

    var body: some View {
        RootTabView()
            // The screens stay alive under the cover, so nobody loses their place.
            .opacity(contentHidden ? 0 : 1)
            .disabled(contentHidden)
            .overlay {
                if contentHidden {
                    ContentUnavailableView {
                        Label("Content hidden", systemImage: "eye.slash")
                    } description: {
                        Text("Capture, sync and notifications keep their current settings.").foregroundStyle(.secondaryText)
                    } actions: {
                        Button("Show content") { contentHidden = false }
                            .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: appearance.effectiveScheme(for: scheme)))
                    }
                }
            }
        .environmentObject(appearance)
        .environmentObject(store)
        .preferredColorScheme(appearance.colorScheme)
        .onOpenURL { url in
            guard store.nativeMode, url.scheme?.lowercased() == "unisync", IncomingLink(url) == .pairing else {
                // A pairing link still waiting for the engine is older than this team invite.
                if case .team = IncomingLink(url) { pendingIncomingURL = nil }
                store.handleIncomingURL(url)
                return
            }
            // iOS may deliver the link before the scene resumes its suspended engine.
            pendingIncomingURL = url
        }
        .onChange(of: scenePhase == .active && store.nativeReady && !store.joiningPairing ? pendingIncomingURL : nil,
                  initial: true) { _, url in
            guard let url, pendingIncomingURL == url else { return }
            pendingIncomingURL = nil
            store.handleIncomingURL(url)
        }
    }
}
