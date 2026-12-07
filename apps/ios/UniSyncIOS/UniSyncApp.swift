import SwiftUI

@main struct UniSyncApp: App {
    @StateObject private var appearance = UniSyncAppearance()
    @StateObject private var store = UniSyncStore()
    @Environment(\.colorScheme) private var scheme
    var body: some Scene { WindowGroup { RootTabView().environmentObject(appearance).environmentObject(store).preferredColorScheme(appearance.colorScheme).tint(appearance.accent.solid(for: appearance.colorScheme ?? scheme)) } }
}
