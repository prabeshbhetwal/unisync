import SwiftUI

@main struct UniSyncApp: App {
    @StateObject private var appearance = UniSyncAppearance()
    @StateObject private var store = UniSyncStore()
    @Environment(\.colorScheme) private var scheme
    @Environment(\.scenePhase) private var scenePhase
    var body: some Scene {
        WindowGroup {
            RootTabView()
                .environmentObject(appearance)
                .environmentObject(store)
                .preferredColorScheme(appearance.colorScheme)
                .tint(appearance.accent.solid(for: appearance.colorScheme ?? scheme))
                .onChange(of: scenePhase, initial: true) { _, phase in
                    store.setAppActive(phase == .active)
                }
        }
    }
}
