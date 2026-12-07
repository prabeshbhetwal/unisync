import SwiftUI

struct CirclePairingView: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var link = ""
    @State private var pin = ""
    @State private var address = ""
    var body: some View {
        NavigationStack { List {
            Section("Signed Device Circle") {
                E2EEStatusChip(status: store.circle)
                if let epoch = store.circle.epoch { Text("Epoch \(epoch)").font(.caption.monospacedDigit()) }
                if store.circle.peers.isEmpty { Text("No devices are paired. This list stays empty until you pair one.").foregroundStyle(.secondary) }
                ForEach(store.circle.peers) { peer in HStack { Image(systemName: peer.platform.lowercased().contains("ios") ? "iphone" : "laptopcomputer"); VStack(alignment: .leading) { Text(peer.name); Text(peer.platform).font(.caption).foregroundStyle(.secondary); Text(peer.diagnosticsLine).font(.caption2).foregroundStyle(.secondary) }; Spacer(); TransportTierBadge(tier: peer.badgeTier) } }
            }
            Section("Add a device") {
                Label("Pairing code unavailable", systemImage: "qrcode")
                Text("Generating a secure pairing code requires the native engine's acceptor API, which is not yet exposed to iOS.").font(.footnote).foregroundStyle(.secondary)
            }
            Section("Join a Circle") {
                TextField("Pairing link", text: $link, axis: .vertical).textInputAutocapitalization(.never).autocorrectionDisabled()
                Button("Join with pairing link") { store.pairWithQr(link.trimmingCharacters(in: .whitespacesAndNewlines)) }.disabled(link.isEmpty || !store.nativeReady)
                TextField("6-digit PIN", text: $pin).keyboardType(.numberPad).onChange(of: pin) { _, value in pin = String(value.filter(\.isNumber).prefix(6)) }
                TextField("Host:port or node ID", text: $address).textInputAutocapitalization(.never).autocorrectionDisabled()
                Text("PIN joining is not yet available on iOS.").font(.footnote).foregroundStyle(.secondary)
            }
        }.navigationTitle("Circle").toolbar { if store.nativeReady { Button("Refresh", systemImage: "arrow.clockwise") { store.refresh() } } } }
    }
}
