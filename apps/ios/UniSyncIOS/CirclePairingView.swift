import SwiftUI
import UniformTypeIdentifiers

struct CirclePairingView: View {
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var showingOffer = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    if let prompt = store.nearbyPairing, !prompt.incoming {
                        Text("Waiting for \(prompt.device_name). Match the code \(prompt.verification_code) on both devices.")
                    }
                    if store.nearbyDevices.isEmpty {
                        Text("No unpaired UniSync devices found on this network.").foregroundStyle(.secondary)
                    }
                    ForEach(store.nearbyDevices) { peer in
                        HStack {
                            Image(systemName: "dot.radiowaves.left.and.right").foregroundStyle(.tint)
                            VStack(alignment: .leading) {
                                Text(peer.device_name)
                                Text(peer.platform).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Pair") { store.requestNearbyPairing(peer) }
                                .buttonStyle(.bordered).frame(minHeight: 44)
                                .accessibilityLabel("Pair with \(peer.device_name)")
                                .disabled(!store.nativeReady || store.requestingPairing || store.nearbyPairing != nil)
                        }
                    }
                } header: {
                    Label("Nearby on this network", systemImage: "antenna.radiowaves.left.and.right")
                        .symbolEffect(.bounce, options: .nonRepeating, value: reduceMotion ? [] : store.nearbyDevices.map(\.id))
                }
                .animation(reduceMotion ? nil : .easeInOut(duration: 0.18), value: store.nearbyDevices.map(\.id))

                Section("Pair a device") {
                    Button("Show 6-digit PIN", systemImage: "number") { showingOffer = true }
                        .accessibilityIdentifier("circle.showPIN")
                    NavigationLink { JoinCircleView() } label: { Label("Join a Circle", systemImage: "link") }
                }
                .disabled(!store.nativeReady)

                Section("Signed Device Circle") {
                    E2EEStatusChip(status: store.circle)
                    if store.circle.peers.isEmpty {
                        Text("Your paired devices will appear here.").foregroundStyle(.secondary)
                    }
                    ForEach(store.circle.peers) { peer in
                        DisclosureGroup {
                            Text(peer.diagnosticsLine).font(.footnote).foregroundStyle(.secondary)
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(peer.name)
                                ViewThatFits(in: .horizontal) {
                                    HStack { Text(peer.platform); TransportTierBadge(tier: peer.badgeTier) }
                                    VStack(alignment: .leading) { Text(peer.platform); TransportTierBadge(tier: peer.badgeTier) }
                                }.font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                    if let epoch = store.circle.epoch { LabeledContent("Circle epoch", value: "\(epoch)").font(.footnote) }
                }
            }
            .navigationTitle("Circle")
            .refreshable { store.refresh() }
            .sheet(isPresented: $showingOffer) { PairingOfferView().presentationDragIndicator(.visible) }
        }
    }
}

private struct JoinCircleView: View {
    private enum Field { case link, pin, address }

    @EnvironmentObject private var store: UniSyncStore
    @FocusState private var field: Field?
    @State private var useLink = false
    @State private var link = ""
    @State private var pin = ""
    @State private var address = ""
    private var trimmedAddress: String { address.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var trimmedLink: String { link.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        Form {
            Picker("Join with", selection: $useLink) {
                Text("6-digit PIN").tag(false)
                Text("Pairing link").tag(true)
            }.pickerStyle(.segmented)
            if useLink {
                Section("Pairing link") {
                    TextField("unisync://…", text: $link, axis: .vertical)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                        .focused($field, equals: .link)
                    Button("Join with Link") {
                        field = nil
                        store.pairWithQr(trimmedLink)
                    }.disabled(trimmedLink.isEmpty || store.joiningPairing)
                }
            } else {
                Section {
                    TextField("6-digit PIN", text: $pin).keyboardType(.numberPad).textContentType(.oneTimeCode)
                        .focused($field, equals: .pin)
                        .onChange(of: pin) { _, value in pin = String(value.filter { $0.isASCII && $0.isNumber }.prefix(6)) }
                    TextField("Host:port or device ID", text: $address, axis: .vertical)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                        .focused($field, equals: .address)
                    Button(store.joiningPairing ? "Joining…" : "Join with PIN") {
                        field = nil
                        store.joinPairing(pin: pin, address: trimmedAddress)
                    }.disabled(pin.count != 6 || trimmedAddress.isEmpty || store.joiningPairing)
                } footer: { Text("Use the PIN and connection address shown on the inviting device.") }
            }
        }
        .disabled(!store.nativeReady)
        .navigationTitle("Join a Circle").navigationBarTitleDisplayMode(.inline)
    }
}

private struct PairingOfferView: View {
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @State private var visible = false
    @State private var startingPeers: Set<String> = []
    @State private var joined = false
    @State private var copied: String?

    private var active: Bool { visible && scenePhase == .active && store.nativeReady && !joined }

    var body: some View {
        NavigationStack {
            List {
                if joined {
                    Label("Device paired", systemImage: "checkmark.shield")
                } else if active, let offer = store.pairingSession {
                    pinRow(offer)
                    addressSection(offer)
                } else if active && !store.offeringPairing {
                    if let message = store.message { Text(message).foregroundStyle(.secondary) }
                    Button("Try Again", systemImage: "arrow.clockwise") { store.offerPairing() }
                } else if active {
                    ProgressView("Preparing PIN…")
                }
            }
            .navigationTitle("6-digit PIN").navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
        .onAppear { startingPeers = Set(store.circle.peers.map(\.id)); visible = true }
        .onDisappear { visible = false; store.cancelPairing() }
        .task(id: active) {
            copied = nil
            guard active else { store.cancelPairing(); return }
            // Let the app finish forwarding this scene transition to the engine.
            await Task.yield()
            if active && !Task.isCancelled { store.offerPairing() }
        }
        .onChange(of: store.circle.peers.map(\.id)) { _, peers in
            if !Set(peers).isSubset(of: startingPeers) { joined = true }
        }
        .onChange(of: store.pairingSession?.expiresAt) { old, current in
            copied = nil
            // Only the native timer's expiry renews an offer. Dismissal and completed handshakes disarm it.
            if active, current == nil, let old, old <= Date() { store.offerPairing() }
        }
    }

    private func pinRow(_ offer: PairingSession) -> some View {
        let spokenPIN = offer.pin.map { String($0) }.joined(separator: " ")
        return TimelineView(.periodic(from: .now, by: 1)) { context in
            let seconds = max(0, Int(ceil(offer.expiresAt.timeIntervalSince(context.date))))
            if seconds > 0 {
                VStack(alignment: .leading, spacing: 8) {
                    Text(offer.pin).font(.system(.largeTitle, design: .monospaced, weight: .semibold))
                        .accessibilityLabel(Text(verbatim: "PIN " + spokenPIN))
                        .accessibilityValue(Text(verbatim: offer.pin))
                        .accessibilityIdentifier("circle.activePIN")
                        .privacySensitive()
                    Text("New PIN in \(seconds)s").font(.footnote.monospacedDigit()).foregroundStyle(.secondary)
                    Button(copied == "pin" ? "PIN Copied" : "Copy PIN", systemImage: "doc.on.doc") {
                        copy(offer.pin, field: "pin", offer: offer)
                    }.frame(minHeight: 44)
                }
            } else { ProgressView("Preparing the next PIN…") }
        }
    }

    private func addressSection(_ offer: PairingSession) -> some View {
        Section {
            if let address = offer.address, !address.isEmpty {
                Text(address).font(.system(.body, design: .monospaced))
                    .accessibilityIdentifier("circle.connectionAddress")
                Button(copied == "address" ? "Address Copied" : "Copy Address", systemImage: "doc.on.doc") {
                    copy(address, field: "address", offer: offer)
                }
                .accessibilityIdentifier("circle.copyAddress")
            } else {
                Text("No connection address available. Check your network or pair using Nearby.").foregroundStyle(.secondary)
            }
        } header: { Text("Connection address") } footer: { Text("Enter this address and the current PIN on the other device.") }
    }

    private func copy(_ text: String, field: String, offer: PairingSession) {
        guard active, store.pairingSession?.expiresAt == offer.expiresAt, offer.expiresAt > Date() else { return }
        UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: text, "com.unisync.origin": Data()]],
                                      options: [.localOnly: true, .expirationDate: offer.expiresAt])
        copied = field
    }
}
