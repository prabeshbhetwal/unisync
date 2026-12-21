import SwiftUI

@main struct UniSyncApp: App {
    @UIApplicationDelegateAdaptor(UniSyncAppDelegate.self) private var appDelegate
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup { UniSyncScene(store: appDelegate.store) }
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
    @AppStorage("workspace.contentHidden") private var contentHidden = false

    var body: some View {
        Group {
            if contentHidden {
                ContentUnavailableView {
                    Label("Content hidden", systemImage: "eye.slash")
                } description: {
                    Text("Capture, sync and notifications keep their current settings.")
                } actions: {
                    Button("Show content") { contentHidden = false }
                        .buttonStyle(.borderedProminent)
                }
            } else {
                RootTabView()
            }
        }
        .environmentObject(appearance)
        .environmentObject(store)
        .preferredColorScheme(appearance.colorScheme)
        .onOpenURL { url in
            guard store.nativeMode, url.scheme?.lowercased() == "unisync", url.host?.lowercased() == "pair" else {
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
