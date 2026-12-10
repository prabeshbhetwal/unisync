import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

@main struct UniSyncApp: App {
    @StateObject private var appearance = UniSyncAppearance()
    @StateObject private var store = UniSyncStore()
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            let effectiveScheme = appearance.effectiveScheme(for: scheme)
            RootTabView()
                .environmentObject(appearance)
                .environmentObject(store)
                .preferredColorScheme(appearance.colorScheme)
                .tint(appearance.accent.solid(for: effectiveScheme))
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
