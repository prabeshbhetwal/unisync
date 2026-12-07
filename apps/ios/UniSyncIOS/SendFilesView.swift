import SwiftUI
import UniformTypeIdentifiers

struct SendFilesView: View {
    @EnvironmentObject private var store: UniSyncStore
    @State private var selectedPeerId: String?
    @State private var note = ""
    @State private var pickingFiles = false

    private var recipients: [CirclePeer] {
        store.circle.peers
    }

    private var selectedNeedsReconnect: Bool {
        recipients.first { $0.deviceId == selectedPeerId }?.online == false
    }

    var body: some View {
        NavigationStack {
            List {
                Section("Direct E2EE File Transfer") {
                    Text("Send any size file directly to connected Circle devices with streaming BLAKE3 verification.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                    if recipients.isEmpty {
                        Text("No other devices are paired. Pair one in Circle before sending files.")
                            .foregroundStyle(.secondary)
                    } else {
                        Picker("Recipient", selection: Binding(
                            get: { selectedPeerId ?? recipients.first { $0.online }?.deviceId ?? recipients.first?.deviceId ?? "" },
                            set: { selectedPeerId = $0 }
                        )) {
                            ForEach(recipients) { peer in
                                Text("\(peer.name) (\(peer.badgeTier.title))").tag(peer.deviceId)
                            }
                        }
                        if recipients.contains(where: { !$0.online }) {
                            Text("Sending to an offline device reconnects over LAN and iroh first.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        TextField("Optional note", text: $note)
                        Button {
                            pickingFiles = true
                        } label: {
                            Label(selectedNeedsReconnect ? "Reconnect and send" : "Pick & Send Files (Any Size)", systemImage: "paperplane.fill")
                        }
                        .disabled(!store.nativeReady)
                    }
                }

                Section("Receiving") {
                    Toggle("Auto-accept from trusted Circle", isOn: Binding(
                        get: { store.autoAcceptTransfers },
                        set: { store.setAutoAcceptTransfers($0) }
                    ))
                }

                if !store.transfers.isEmpty {
                    Section("Transfers (\(store.transfers.count))") {
                        ForEach(store.transfers) { t in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Text("\(t.direction == "outgoing" ? "To" : "From") \(t.peer_device_name)")
                                        .font(.headline)
                                    Spacer()
                                    Text(t.status.capitalized)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Text("\(t.total_files) file(s) · \(ByteCountFormatter.string(fromByteCount: t.transferred_bytes, countStyle: .file)) / \(ByteCountFormatter.string(fromByteCount: t.total_bytes, countStyle: .file))")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                if t.status == "transferring" || t.status == "completed" {
                                    let ratio = t.total_bytes > 0 ? Double(t.transferred_bytes) / Double(t.total_bytes) : (t.status == "completed" ? 1.0 : 0.0)
                                    ProgressView(value: min(max(ratio, 0), 1))
                                }
                                HStack {
                                    if t.direction == "incoming" && t.status == "offered" {
                                        Button("Accept") { store.acceptTransfer(t.transfer_id) }
                                            .buttonStyle(.borderedProminent)
                                        Button("Decline", role: .destructive) { store.declineTransfer(t.transfer_id) }
                                    } else if t.status == "transferring" || (t.direction == "outgoing" && t.status == "offered") {
                                        Button("Cancel", role: .destructive) { store.cancelTransfer(t.transfer_id) }
                                    }
                                }
                            }
                            .padding(.vertical, 4)
                        }
                    }
                }
            }
            .navigationTitle("Send Files")
            .fileImporter(
                isPresented: $pickingFiles,
                allowedContentTypes: [.item],
                allowsMultipleSelection: true
            ) { result in
                if case .success(let urls) = result,
                   let peerId = selectedPeerId ?? onlinePeers.first?.deviceId {
                    store.sendFiles(toPeerId: peerId, urls: urls, note: note.isEmpty ? nil : note)
                    note = ""
                }
            }
        }
    }
}
