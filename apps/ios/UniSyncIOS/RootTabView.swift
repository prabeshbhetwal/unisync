import SwiftUI

struct RootTabView: View {
    @EnvironmentObject private var store: UniSyncStore
    @AppStorage("onboarding.complete") private var onboardingComplete = false
    @State private var tab = 0
    @Environment(\.scenePhase) private var scenePhase
    var body: some View {
        TabView(selection: $tab) {
            ClipboardFeedView().tabItem { Label("Clipboard", systemImage: "doc.on.clipboard") }.tag(0)
            CirclePairingView().tabItem { Label("Circle", systemImage: "laptopcomputer.and.iphone") }.tag(1)
            SettingsView().tabItem { Label("Settings", systemImage: "gearshape") }.tag(2)
        }
        .onChange(of: scenePhase) { _, phase in if phase == .active { store.refresh() } }
        .overlay(alignment: .bottom) {
            VStack(spacing: 8) {
                if let arrival = store.arrival { ToastBanner(text: "From \(arrival.item.sourceDevice) · \(arrival.item.type.title)", actionTitle: "Copy") { store.copy(arrival.item); store.arrival = nil } }
                if let deletion = store.pendingDeletes.last { ToastBanner(text: "Item removed · Undo within 60 seconds", actionTitle: "Undo") { store.undo(deletion) } }
            }.padding(.bottom, 55)
        }
        .fullScreenCover(isPresented: Binding(get: { !onboardingComplete }, set: { if !$0 { onboardingComplete = true } })) {
            OnboardingView { pair in onboardingComplete = true; if pair { tab = 1 } }
        }
        .alert("UniSync", isPresented: Binding(get: { store.message != nil }, set: { if !$0 { store.message = nil } })) { Button("OK") { store.message = nil } } message: { Text(store.message ?? "") }
    }
}
