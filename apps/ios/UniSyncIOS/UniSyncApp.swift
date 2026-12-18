import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@main struct UniSyncApp: App {
    @StateObject private var appearance = UniSyncAppearance()
    @StateObject private var store = UniSyncStore()
    @Environment(\.scenePhase) private var scenePhase
    @AppStorage("workspace.contentHidden") private var contentHidden = false

    var body: some Scene {
        WindowGroup {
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
                    store.handleIncomingURL(url)
                }
                .onChange(of: scenePhase, initial: true) { _, phase in
                    store.handleScenePhase(phase)
                }
                #if canImport(UIKit)
                .onReceive(NotificationCenter.default.publisher(for: UIApplication.didEnterBackgroundNotification)) { _ in
                    store.handleDidEnterBackground()
                }
                #endif
        }
    }
}
