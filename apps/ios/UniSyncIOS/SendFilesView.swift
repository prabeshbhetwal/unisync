import SwiftUI
import UniformTypeIdentifiers

struct SendFilesView: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var selectedPeerID: String?
    @State private var files: [TransferDraftFile] = []
    @State private var note = ""
    @State private var pickingFiles = false
    @State private var showingOptions = false
    @State private var dropTargeted = false
    @State private var sending = false
    @State private var errorMessage: String?

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }
    private var recipient: CirclePeer? { store.circle.peers.first { $0.id == selectedPeerID } }

    var body: some View {
        NavigationStack {
            List {
                if !store.transferQueueEntries.isEmpty {
                    Section("Queued from Share") {
                        ForEach(store.transferQueueEntries) { entry in
                            SharedQueueEntryRow(entry: entry)
                        }
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }
                Section("Recipient") {
                    if store.circle.peers.isEmpty {
                        Label("Pair a device in Circle to send or receive files.", systemImage: "laptopcomputer.and.iphone")
                            .foregroundStyle(.secondary)
                    } else {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 100), spacing: 8)], alignment: .leading, spacing: 12) {
                            ForEach(store.circle.peers) { peer in recipientButton(peer) }
                        }
                        .padding(.vertical, 6)
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .disabled(sending)

                Section("Files") {
                    Button { pickingFiles = true } label: {
                        VStack(spacing: 8) {
                            Image(systemName: dropTargeted ? "tray.and.arrow.down.fill" : "tray.and.arrow.down")
                                .font(.largeTitle)
                                .accessibilityHidden(true)
                            Text(dropTargeted ? "Drop to add files" : "Choose or drop files")
                                .font(.headline)
                        }
                        .frame(maxWidth: .infinity, minHeight: 96)
                        .padding(8)
                        .background(
                            appearance.accent.color(dropTargeted ? "subtleHover" : "subtle", for: effectiveScheme),
                            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                        )
                        .overlay {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(
                                    appearance.accent.color(dropTargeted ? "solid" : "border", for: effectiveScheme),
                                    style: StrokeStyle(lineWidth: 1.5, dash: [6, 5])
                                )
                        }
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(appearance.accent.color("fg", for: effectiveScheme))
                    .accessibilityIdentifier("send.chooseFiles")
                    .accessibilityHint("Opens the Files picker. You can also drop documents here.")
                    .dropDestination(for: TransferDraftFile.self) { dropped, _ in
                        guard !sending, !dropped.isEmpty else { return false }
                        add(dropped)
                        return true
                    } isTargeted: { dropTargeted = $0 }
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: dropTargeted)

                    ForEach(files) { file in
                        HStack {
                            Label(file.url.lastPathComponent, systemImage: "doc").lineLimit(2)
                            Spacer()
                            Button("Remove \(file.url.lastPathComponent)", systemImage: "minus.circle") {
                                files.removeAll { $0.id == file.id }
                            }
                            .labelStyle(.iconOnly)
                            .buttonStyle(.borderless)
                            .frame(minWidth: 44, minHeight: 44)
                        }
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                .disabled(sending)

                if !files.isEmpty {
                    Section {
                        TextField("Optional note", text: $note, axis: .vertical).disabled(sending)
                        Button {
                            guard let recipient, !sending else { return }
                            sending = true
                            Task { await send(to: recipient) }
                        } label: {
                            if sending {
                                HStack(spacing: 8) {
                                    ProgressView()
                                        .tint(appearance.accent.onSolid(for: effectiveScheme))
                                    Text("Starting transfer…")
                                }
                                .frame(maxWidth: .infinity)
                            } else {
                                Label(sendLabel, systemImage: "paperplane.fill")
                                    .frame(maxWidth: .infinity)
                            }
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                        .disabled(recipient == nil || !store.nativeReady || sending)
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if let errorMessage {
                    Section {
                        Label(errorMessage, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                if !store.interruptedTransfers.isEmpty {
                    Section {
                        ForEach(store.interruptedTransfers) { interrupted in
                            InterruptedTransferRow(record: interrupted)
                        }
                    } header: {
                        Text("Interrupted by iOS")
                    } footer: {
                        Text("iOS suspends peer-to-peer sockets when UniSync leaves the foreground. Re-send any unfinished files while keeping UniSync open.")
                    }
                    .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
                }

                Section {
                    if store.transfers.isEmpty {
                        Text("No transfers yet. Send files above, or incoming transfers from your Circle will appear here.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(store.transfers) { TransferRow(transfer: $0) }
                    }
                } header: {
                    Text("Active & Recent Transfers")
                } footer: {
                    if store.hasActiveTransfers {
                        Text("Keep UniSync open until active transfers complete. iOS stops network transfers if the app is suspended.")
                    }
                }
                .listRowBackground(UniSyncTokens.color("surface.raised", effectiveScheme))
            }
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .navigationTitle("File Transfers")
            .toolbar {
                e2eeToolbarItem(placement: .topBarLeading, status: store.circle, accessibilityID: nil)
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        showingOptions = true
                    } label: {
                        Label("Transfer Settings", systemImage: "slider.horizontal.3")
                            .frame(minWidth: 44, minHeight: 44)
                    }
                }
            }
            .onChange(of: store.circle.peers.map(\.id), initial: true) { _, _ in
                if selectedPeerID == nil {
                    selectedPeerID = store.circle.peers.first(where: \.online)?.id ?? store.circle.peers.first?.id
                }
            }
            .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
                switch result {
                case .success(let urls): add(urls.map { TransferDraftFile(url: $0) })
                case .failure(let error):
                    if (error as NSError).code != NSUserCancelledError {
                        errorMessage = error.localizedDescription
                    }
                }
            }
            .sheet(isPresented: $showingOptions) {
                NavigationStack {
                    Form {
                        Section("Receiving") {
                            Toggle("Auto-accept from trusted Circle", isOn: Binding(
                                get: { store.autoAcceptTransfers },
                                set: { store.setAutoAcceptTransfers($0) }
                            ))
                            .disabled(!store.nativeReady)
                        }
                    }
                    .scrollContentBackground(.hidden)
                    .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
                    .navigationTitle("Transfer settings")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button("Done") { showingOptions = false }
                        }
                    }
                }
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
                .presentationCornerRadius(28)
            }
        }
    }

    private var sendLabel: String {
        guard let recipient else { return "Choose a recipient" }
        return recipient.online ? "Send to \(recipient.name)" : "Reconnect and send to \(recipient.name)"
    }

    private func recipientButton(_ peer: CirclePeer) -> some View {
        let selected = peer.id == selectedPeerID
        let initials = peer.name.split(whereSeparator: \.isWhitespace).prefix(2).compactMap(\.first).map(String.init).joined()
        return Button { selectedPeerID = peer.id } label: {
            VStack(spacing: 5) {
                ZStack(alignment: .bottomTrailing) {
                    Text(initials.isEmpty ? "?" : initials.uppercased())
                        .font(.headline)
                        .foregroundStyle(
                            selected
                                ? appearance.accent.color("fg", for: effectiveScheme)
                                : UniSyncTokens.color("text.primary", effectiveScheme)
                        )
                        .frame(width: 50, height: 50)
                        .background(
                            selected
                                ? appearance.accent.color("subtle", for: effectiveScheme)
                                : UniSyncTokens.color("surface.overlay", effectiveScheme),
                            in: Circle()
                        )
                        .overlay {
                            if selected {
                                Circle().strokeBorder(appearance.accent.solid(for: effectiveScheme), lineWidth: 2)
                            }
                        }
                    if selected {
                        Image(systemName: "checkmark.circle.fill")
                            .symbolRenderingMode(.palette)
                            .foregroundStyle(
                                appearance.accent.onSolid(for: effectiveScheme),
                                appearance.accent.solid(for: effectiveScheme)
                            )
                            .accessibilityHidden(true)
                    }
                }
                Text(peer.name)
                    .font(.subheadline.weight(selected ? .semibold : .regular))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                    .multilineTextAlignment(.center)
                Text(peer.badgeTier.title)
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("\(peer.name), \(peer.badgeTier.title)")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func add(_ selection: [TransferDraftFile]) {
        errorMessage = nil
        for file in selection where !files.contains(where: { $0.url == file.url }) { files.append(file) }
    }

    @MainActor private func send(to peer: CirclePeer) async {
        defer { sending = false }
        do {
            try await store.startFileTransfer(toPeerId: peer.id, urls: files.map(\.url), note: note.isEmpty ? nil : note)
            files.removeAll()
            note = ""
            errorMessage = nil
        } catch { errorMessage = error.localizedDescription }
    }
}

private struct InterruptedTransferRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let record: InterruptedTransferRecord

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("\(record.direction == "outgoing" ? "To" : "From") \(record.peerName)")
                    .font(.headline)
                Spacer()
                Label("Interrupted", systemImage: "pause.circle.fill")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
            }
            Text("\(record.completedFiles) of \(record.totalFiles) \(record.totalFiles == 1 ? "file" : "files") · \(ByteCountFormatter.string(fromByteCount: record.transferredBytes, countStyle: .file)) of \(ByteCountFormatter.string(fromByteCount: record.totalBytes, countStyle: .file))")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
            Text(record.reason)
                .font(.footnote)
                .foregroundStyle(.secondary)
            Button("Dismiss") {
                store.dismissInterruptedTransfer(record.id)
            }
            .buttonStyle(UniSyncSecondaryButtonStyle(schemeOverride: effectiveScheme))
        }
        .padding(.vertical, 4)
    }
}

private struct TransferRow: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.colorScheme) private var scheme
    let transfer: NativeFileTransfer

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("\(transfer.direction == "outgoing" ? "To" : "From") \(transfer.peer_device_name)")
                .font(.headline)
            Text("\(transfer.status.capitalized) · \(transfer.total_files) \(transfer.total_files == 1 ? "file" : "files")")
            Text("\(ByteCountFormatter.string(fromByteCount: transfer.transferred_bytes, countStyle: .file)) of \(ByteCountFormatter.string(fromByteCount: transfer.total_bytes, countStyle: .file))")
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
            if transfer.status == "transferring" || transfer.status == "completed" {
                let ratio = transfer.total_bytes > 0 ? Double(transfer.transferred_bytes) / Double(transfer.total_bytes) : (transfer.status == "completed" ? 1.0 : 0.0)
                ProgressView(value: min(max(ratio, 0), 1))
            }
            if let error = transfer.error, !error.isEmpty {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
            }
            if transfer.direction == "incoming" && transfer.status == "offered" {
                HStack(spacing: 10) {
                    Button("Accept") { store.acceptTransfer(transfer.id) }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                    Button("Decline", role: .destructive) { store.declineTransfer(transfer.id) }
                        .buttonStyle(.bordered)
                        .frame(minHeight: 44)
                }
            } else if transfer.status == "transferring" || (transfer.direction == "outgoing" && transfer.status == "offered") {
                Button("Cancel transfer", role: .destructive) { store.cancelTransfer(transfer.id) }
                    .buttonStyle(.bordered)
                    .frame(minHeight: 44)
            }
        }
        .padding(.vertical, 4)
    }
}

// A received Transferable file only exists during the import callback.
// Hold a private copy until the draft is removed or the native transfer finishes staging it.
private final class DropDirectory: Sendable {
    let url: URL
    init() throws {
        url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
    }
    deinit { try? FileManager.default.removeItem(at: url) }
}

private struct TransferDraftFile: Identifiable, Transferable {
    let id = UUID()
    let url: URL
    private var owner: DropDirectory?

    init(url: URL) { self.url = url }

    private init(copying source: URL) throws {
        guard source.isFileURL else { throw CocoaError(.fileReadUnsupportedScheme) }
        let scope = source.startAccessingSecurityScopedResource()
        defer { if scope { source.stopAccessingSecurityScopedResource() } }
        let directory = try DropDirectory()
        let target = directory.url.appendingPathComponent(source.lastPathComponent)
        var coordinationError: NSError?
        var copyError: Error?
        NSFileCoordinator().coordinate(readingItemAt: source, options: [], error: &coordinationError) { coordinated in
            do { try FileManager.default.copyItem(at: coordinated, to: target) }
            catch { copyError = error }
        }
        if let error = coordinationError as Error? ?? copyError { throw error }
        owner = directory
        url = target
    }

    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(importedContentType: .fileURL) { data in
            guard let url = URL(dataRepresentation: data, relativeTo: nil), url.isFileURL else { throw URLError(.badURL) }
            return try TransferDraftFile(copying: url)
        }
        FileRepresentation(importedContentType: .folder) { file in try TransferDraftFile(copying: file.file) }
        FileRepresentation(importedContentType: .data) { file in try TransferDraftFile(copying: file.file) }
    }
}
