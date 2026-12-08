import SwiftUI

struct RootTabView: View {
    @EnvironmentObject private var store: UniSyncStore
    @AppStorage("onboarding.complete") private var onboardingComplete = false
    @State private var tab = 0
    @State private var incomingPairing: NativeNearbyPairing?
    @State private var alertMessage: String?
    var body: some View {
        TabView(selection: $tab) {
            ClipboardFeedView().tabItem { Label("Clipboard", systemImage: "doc.on.clipboard") }.tag(0)
            SendFilesView().tabItem { Label("Send", systemImage: "paperplane") }.tag(1)
            CirclePairingView().tabItem { Label("Circle", systemImage: "laptopcomputer.and.iphone") }.tag(2)
            SettingsView().tabItem { Label("Settings", systemImage: "gearshape") }.tag(3)
        }
        .onChange(of: store.nearbyPairing) { _, prompt in
            incomingPairing = prompt?.incoming == true ? prompt : nil
        }
        .overlay(alignment: .bottom) {
            VStack(spacing: 8) {
                if let arrival = store.arrival { ToastBanner(text: "From \(arrival.item.sourceDevice) · \(arrival.item.type.title)", actionTitle: "Copy") { store.copy(arrival.item); store.arrival = nil } }
                if let deletion = store.pendingDeletes.last { ToastBanner(text: "Item removed · Undo within 60 seconds", actionTitle: "Undo") { store.undo(deletion) } }
            }.padding(.bottom, 55)
        }
        .fullScreenCover(isPresented: Binding(get: { !onboardingComplete }, set: { if !$0 { onboardingComplete = true } })) {
            OnboardingView { pair in onboardingComplete = true; if pair { tab = 2 } }
        }
        .onChange(of: store.message, initial: true) { _, message in
            alertMessage = message
        }
        .alert("UniSync", isPresented: Binding(
            get: { alertMessage != nil }, set: { if !$0 { alertMessage = nil } }
        )) {
            Button("OK") { store.message = nil }
        } message: {
            Text(alertMessage ?? "")
        }
        .alert("Pair with \(incomingPairing?.device_name ?? "nearby device")?", isPresented: Binding(
            get: { incomingPairing != nil }, set: { if !$0 { incomingPairing = nil } }
        ), presenting: incomingPairing) { prompt in
            Button("Approve") { store.respondToNearbyPairing(prompt, approve: true) }
            Button("Deny", role: .cancel) { store.respondToNearbyPairing(prompt, approve: false) }
        } message: { prompt in
            Text("\(prompt.platform) · Confirm the requesting device shows code \(prompt.verification_code).")
        }
    }
}
