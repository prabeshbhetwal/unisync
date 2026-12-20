import SwiftUI

struct ShareSheetView: View {
    let ids: [UUID]
    private let source: PasteItem?
    @EnvironmentObject private var store: UniSyncStore
    @Environment(\.scenePhase) private var phase
    @Environment(\.dismiss) private var dismiss
    @State private var draft: MultiTeamShareState
    @StateObject private var delivery = MultiTeamDelivery()
    @State private var teams: [ShareTeam] = []
    @State private var versions: [String: String] = [:]
    @State private var teamStatus: String? = "Loading teams…"
    @State private var originalDescription = ""
    @State private var metadataLoaded = false
    @State private var originalTags = ""
    @State private var sending = false
    @State private var confirm = false
    @State private var external = false
    @State private var result: String?
    @State private var problem: String?

    init(ids: [UUID], destination: MultiTeamShareState.Destination = .clipboard, source: PasteItem? = nil) {
        self.source = source
        self.ids = ids
        _draft = State(initialValue: MultiTeamShareState(destination: destination))
    }

    private var clips: [PasteItem] {
        ids.compactMap { id in store.items.first { $0.id == id } ?? (source?.id == id ? source : nil) }
    }
    private var itemIDs: [String] { ids.map { $0.uuidString.lowercased() } }
    private var peers: [SharedPeerSummary] {
        store.circle.peers.map {
            SharedPeerSummary(deviceId: $0.id, name: $0.name, platform: $0.platform, online: $0.online, transportTitle: "")
        }
    }
    private var canEdit: Bool {
        metadataLoaded && !ids.isEmpty && ids.allSatisfy { store.captureTicket(for: $0) != nil }
    }
    private var ready: Bool {
        guard !ids.isEmpty, !sending, store.nativeReady else { return false }
        switch draft.destination {
        case .clipboard:
            return clips.count == ids.count && (draft.clipboardDescription != originalDescription || draft.tagText != originalTags)
        case .circle:
            return clips.count == ids.count && !clips.contains(where: \.isOtp) && !draft.devices.isEmpty && draft.devices.isSubset(of: Set(peers.map(\.id)))
        case .teams:
            return !store.teamActionInProgress && draft.recipientCount > 0 && teamStatus == nil && versions.count == ids.count
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let result {
                    Text(result).font(.headline)
                    Button("Done") { dismiss() }.buttonStyle(.borderedProminent)
                } else {
                    if ids.count == 1, let clip = clips.first {
                        Label(clip.isOtp ? "Verification code" : (clip.fileName ?? clip.text), systemImage: clip.type.symbol)
                            .font(.headline).lineLimit(2)
                    } else {
                        Text("\(ids.count) selected clips").font(.headline)
                    }
                    ShareDestinationFields(draft: $draft, peers: peers, teams: teams,
                                           canEditDescription: canEdit, teamStatus: teamStatus, reloadTeams: loadTeams)
                    if draft.destination == .circle, clips.contains(where: \.isOtp) {
                        Text("Verification codes use the separate code sync settings.").font(.footnote)
                    } else if draft.destination == .circle, !draft.circleNote.isEmpty {
                        Text("With a note, clips are sent as file transfers. Text becomes a .txt file.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    if draft.destination == .clipboard, ids.count > 1 {
                        Text("Tags are added to all selected clips.").font(.footnote).foregroundStyle(.secondary)
                    }
                    if draft.destination == .clipboard, let problem { Text(problem).font(.footnote).foregroundStyle(.secondary) }
                    if ids.count == 1, let clip = clips.first, !clip.isOtp {
                        Button("Share with another app", systemImage: "square.and.arrow.up") { external = true }
                            .sheet(isPresented: $external) { ClipboardShareView(item: clip) }
                    }
                }
            }
            .disabled(sending)
            .padding()
        }
        .navigationTitle("Share")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(sending)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Close") { dismiss() }.disabled(sending)
            }
        }
        .onChange(of: phase) { _, phase in
            if phase == .background { delivery.undo() }
        }
        .interactiveDismissDisabled(sending)
        .safeAreaInset(edge: .bottom) {
            if sending { ShareProgress(delivery: delivery, fallback: "Working…") }
            else if result == nil {
                Button {
                    if draft.destination == .clipboard { submit() } else { confirm = true }
                } label: {
                    Text(draft.destination == .clipboard ? "Save changes" : "Review send")
                        .frame(maxWidth: .infinity, minHeight: 36)
                }
                .buttonStyle(.borderedProminent).disabled(!ready).padding()
            }
        }
        .confirmationDialog("Send \(ids.count) clips?", isPresented: $confirm, titleVisibility: .visible) {
            Button("Send") { submit() }
        } message: {
            Text(draft.destination == .circle
                 ? peers.filter { draft.devices.contains($0.id) }.map(\.name).joined(separator: ", ")
                 : teams.filter { draft.selected[$0.id] != nil }.map { "\($0.name) · \(draft.selected[$0.id]?.count ?? 0)" }.joined(separator: "\n"))
        }
        .task {
            guard !metadataLoaded else { return }
            if ids.count == 1, let clip = clips.first {
                originalTags = clip.tags.joined(separator: ", ")
                draft.tagText = originalTags
                do {
                    let metadata = try await MobileWorkspace.request("share.metadata", ["item_id": clip.id.uuidString])
                    originalDescription = metadata["description"] as? String ?? ""
                    draft.clipboardDescription = originalDescription
                    metadataLoaded = true
                } catch { problem = "Couldn’t read this clip’s description." }
            } else { metadataLoaded = true }
        }
        .task(id: draft.destination) {
            if draft.destination == .teams, teams.isEmpty { await loadTeams() }
        }
    }

    private func loadTeams() async {
        teamStatus = "Loading teams…"
        do {
            let directory = try await ShareTeam.load()
            let reviewed = try await delivery.review(itemIDs)
            try Task.checkCancellation()
            teams = directory
            versions = reviewed
            teamStatus = nil
        } catch { teamStatus = error.localizedDescription }
    }

    private func submit() {
        guard ready else { return }
        sending = true
        problem = nil
        Task {
            defer { sending = false; store.refresh() }
            do {
                for id in ids { try await store.requireVisible(id) }
                switch draft.destination {
                case .teams:
                    guard phase == .active, !store.teamActionInProgress else {
                        throw SharedBridgeError(message: "Return to the app and review your selection.")
                    }
                    store.teamActionInProgress = true
                    defer { store.teamActionInProgress = false }
                    result = try await delivery.send(draft, ids: itemIDs, versions: versions)
                case .clipboard:
                    try await save()
                    result = "Saved to Clipboard"
                case .circle:
                    result = try await sendToCircle()
                }
            } catch {
                if draft.destination == .clipboard { problem = error.localizedDescription }
                else { result = error.localizedDescription + "\nCheck history before trying again." }
            }
        }
    }

    private func save() async throws {
        for id in ids {
            if draft.clipboardDescription != originalDescription {
                guard let ticket = store.captureTicket(for: id) else {
                    throw SharedBridgeError(message: "The capture ticket has expired.")
                }
                try await draft.saveDescription(id: id, ticket: ticket)
            }
            if draft.tagText != originalTags {
                let existing = ids.count == 1 ? [] : (clips.first { $0.id == id }?.tags ?? [])
                let tags = existing + draft.tags.filter { !existing.contains($0) }
                let response: NativeUpdatedResult = try await Task.detached {
                    try SharedNativeCapture.decode(UniSyncIOSBridge.shared.setTags(id, tags: tags))
                }.value
                guard response.updated else { throw SharedBridgeError(message: "Tags weren’t updated.") }
            }
        }
    }

    private func sendToCircle() async throws -> String {
        guard clips.count == ids.count else { throw SharedBridgeError(message: "A clip is no longer available.") }
        if draft.circleNote.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            var acknowledged = 0
            for peer in draft.devices {
                for id in ids {
                    let data = try await MobileWorkspace.request("workspace.sync", ["device_id": peer, "item_id": id.uuidString])
                    if data["acknowledged"] as? Bool == true { acknowledged += 1 }
                }
            }
            return "\(acknowledged) of \(ids.count * draft.devices.count) sync requests confirmed."
        }
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        var urls: [URL] = []
        for (index, clip) in clips.enumerated() {
            if clip.type == .file || clip.type == .image {
                urls += try await store.prepareAttachments(clip)
            } else {
                let url = directory.appending(path: "Clip-\(index + 1).txt")
                let text = try await store.fullText(clip)
                try text.write(to: url, atomically: true, encoding: .utf8)
                urls.append(url)
            }
        }
        for id in ids { try await store.requireVisible(id) }
        let batch = try await store.startFileTransferBatch(toPeerIds: draft.devices.sorted(), urls: urls, note: draft.circleNote)
        return batch.targetSummaryBadge + " · Check Transfers for progress."
    }
}
