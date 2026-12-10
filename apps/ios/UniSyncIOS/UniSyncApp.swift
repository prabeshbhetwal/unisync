import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@main struct UniSyncApp: App {
    @StateObject private var appearance = UniSyncAppearance()
    @StateObject private var store = UniSyncStore()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootTabView()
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
