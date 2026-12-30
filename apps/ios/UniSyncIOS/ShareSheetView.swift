import SwiftUI

struct ShareSheetView: View {
    let ids: [UUID]
    private let source: PasteItem?
    @EnvironmentObject private var store: UniSyncStore
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    private var colors: ColorScheme { appearance.effectiveScheme(for: scheme) }
    @Environment(\.scenePhase) private var phase
    @Environment(\.dismiss) private var dismiss
    @State private var draft: MultiTeamShareState
    @StateObject private var delivery = MultiTeamDelivery()
    @State private var teams: [ShareTeam] = []
    @State private var versions: [String: String] = [:]
    @State private var teamStatus: String? = "Loading teams…"
    @State private var originalDescription = ""
    @State private var metadataLoaded = false
    @State private var originalTags: [String] = []
    @State private var metadataFailed = false
    @State private var metadataAttempt = 0
    @State private var reviewAttempt = 0
    @State private var loadingTeams = false
    @State private var sending = false
    @State private var canCancelSend = false
    @State private var sendProgressText = "Working…"
    @State private var submitTask: Task<Void, Never>?
    @State private var leftDuringReview = false
    @State private var confirm = false
    @State private var external = false
    @State private var result: String?
    @State private var problem: String?

    init(ids: [UUID], destination: MultiTeamShareState.Destination = .clipboard, source: PasteItem? = nil,
         teamSpace: String? = nil) {
        self.source = source
        self.ids = ids
        _draft = State(initialValue: MultiTeamShareState(destination: destination, teamSpace: teamSpace))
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
    private var descriptionChanged: Bool {
        metadataLoaded && draft.trimmedDescription != originalDescription.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    private var tagsChanged: Bool {
        if ids.count == 1 { return draft.tags != originalTags }
        let additions = Set(draft.tags)
        return clips.contains { clip in !additions.isSubset(of: clip.tags) }
    }
    private var ready: Bool {
        guard !ids.isEmpty, !sending, store.nativeReady else { return false }
        switch draft.destination {
        case .clipboard:
            return clips.count == ids.count && (descriptionChanged || tagsChanged)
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
                    Button("Done") { dismiss() }.buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: colors))
                } else {
                    if ids.count == 1, let clip = clips.first {
                        Label(clip.isOtp ? "Verification code" : (clip.fileName ?? clip.text), systemImage: clip.type.symbol)
                            .font(.headline).lineLimit(2)
                    } else {
                        Text("\(ids.count) selected clips").font(.headline)
                    }
                    ShareDestinationFields(draft: $draft, peers: peers, teams: teams,
                                           canEditDescription: canEdit, descriptionUnavailable: !metadataLoaded,
                                           teamStatus: teamStatus, reloadingTeams: loadingTeams) {
                        reviewAttempt += 1
                    }
                    if draft.destination == .clipboard, !metadataLoaded {
                        if metadataFailed {
                            Text("Couldn’t read this clip’s description.").font(.footnote)
                            Button("Retry") { metadataAttempt += 1 }
                        } else { ProgressView("Loading description…") }
                    }
                    if draft.destination == .circle, clips.contains(where: \.isOtp) {
                        Text("Verification codes use the separate code sync settings.").font(.footnote)
                    } else if draft.destination == .circle, !draft.trimmedCircleNote.isEmpty {
                        Text("With a note, clips are sent as file transfers. Text becomes a .txt file.")
                            .font(.footnote).foregroundStyle(.secondaryText)
                    } else if draft.destination == .circle {
                        let hasAttachments = clips.contains { $0.type == .file || $0.type == .image }
                        let hasNonAttachments = clips.contains { $0.type != .file && $0.type != .image }
                        if hasAttachments && hasNonAttachments {
                            Text("Images and files send as full originals via Transfers. Text clips stay as text.")
                                .font(.footnote).foregroundStyle(.secondaryText)
                        } else if hasAttachments {
                            Text("Images and files send as full originals via Transfers.")
                                .font(.footnote).foregroundStyle(.secondaryText)
                        }
                    }
                    if draft.destination == .clipboard, ids.count > 1 {
                        Text("Tags are added to all selected clips.").font(.footnote).foregroundStyle(.secondaryText)
                    }
                    if (draft.destination == .clipboard || draft.destination == .circle), let problem {
                        Text(problem)
                            .font(.footnote)
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", colors))
                    }
                    if ids.count == 1, let clip = clips.first, !clip.isOtp {
                        Button("Share with another app", systemImage: "square.and.arrow.up") { external = true }
                            .sheet(isPresented: $external) {
                                ClipboardShareView(item: clip)
                                    .modifier(SpaceChangeCover(itemID: clip.id, close: { external = false }))
                            }
                    }
                }
            }
            .disabled(sending)
            .padding()
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(UniSyncTokens.color("surface.raised", colors), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .padding()
        }
        .scrollContentBackground(.hidden)
        .background(UniSyncTokens.color("surface.canvas", colors))
        .navigationTitle("Share")
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(sending)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Close") { dismiss() }.disabled(sending)
            }
        }
        .onChange(of: draft.destination) { _, _ in
            problem = nil
        }
        .onChange(of: phase) { _, phase in
            if phase == .background, sending, draft.destination == .teams {
                leftDuringReview = true
                delivery.undo()
            }
        }
        .onDisappear {
            delivery.undo()
            // Once a Circle send has started native offers/syncs (canCancelSend == false),
            // let it finish recording and syncing companion text instead of dropping pending text.
            if draft.destination != .circle || canCancelSend {
                submitTask?.cancel()
            }
        }
        .interactiveDismissDisabled(sending)
        .safeAreaInset(edge: .bottom) {
            if sending {
                if draft.destination == .teams {
                    ShareProgress(delivery: delivery, fallback: "Working…")
                } else {
                    HStack {
                        ProgressView()
                        Text(sendProgressText)
                        Spacer()
                        if canCancelSend {
                            Button("Cancel") { cancelInFlightSend() }
                                .buttonStyle(.bordered)
                        }
                    }
                    .padding()
                }
            } else if result == nil {
                Button {
                    if draft.destination == .clipboard { submit() } else { confirm = true }
                } label: {
                    Text(draft.destination == .clipboard ? "Save changes" : "Review send")
                        .frame(maxWidth: .infinity, minHeight: 36)
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: colors)).disabled(!ready).padding()
            }
        }
        .confirmationDialog("Send \(ids.count) clips?", isPresented: $confirm, titleVisibility: .visible) {
            Button("Send") { submit() }
        } message: {
            Text(draft.destination == .circle
                 ? peers.filter { draft.devices.contains($0.id) }.map(\.name).joined(separator: ", ")
                 : teams.filter { draft.selected[$0.id] != nil }.map { "\($0.name) · \(draft.selected[$0.id]?.count ?? 0)" }.joined(separator: "\n"))
        }
        .task(id: metadataAttempt) {
            guard !metadataLoaded else { return }
            guard ids.count == 1, let clip = clips.first else { metadataLoaded = true; return }
            if metadataAttempt == 0 {
                draft.tagText = clip.tags.joined(separator: ", ")
                originalTags = draft.tags
            }
            metadataFailed = false
            do {
                let description = try await MultiTeamShareState.loadDescription(id: clip.id)
                try Task.checkCancellation()
                originalDescription = description
                draft.clipboardDescription = description
                metadataLoaded = true
            } catch { metadataFailed = !Task.isCancelled }
        }
        .task(id: draft.destination == .teams ? reviewAttempt : nil) {
            guard draft.destination == .teams else {
                versions = [:]
                teamStatus = "Loading teams…"
                return
            }
            await loadTeams()
        }
    }

    private func loadTeams() async {
        loadingTeams = true
        versions = [:]
        teamStatus = "Loading teams…"
        defer { if !Task.isCancelled { loadingTeams = false } }
        do {
            let directory = try await ShareTeam.load()
            try Task.checkCancellation()
            teams = directory
            draft.prune(against: directory)
            let reviewed = try await delivery.review(itemIDs)
            try Task.checkCancellation()
            versions = reviewed
            teamStatus = nil
        } catch { if !Task.isCancelled { teamStatus = error.localizedDescription } }
    }

    private func cancelInFlightSend() {
        guard canCancelSend else { return }
        canCancelSend = false
        sendProgressText = "Cancelling…"
        submitTask?.cancel()
    }

    private func submit() {
        guard ready else { return }
        sending = true
        canCancelSend = draft.destination == .circle
        sendProgressText = draft.destination == .circle ? "Preparing…" : "Working…"
        leftDuringReview = false
        problem = nil
        submitTask = Task {
            defer {
                submitTask = nil
                sending = false
                canCancelSend = false
                sendProgressText = "Working…"
                store.refresh()
            }
            do {
                for id in ids {
                    try Task.checkCancellation()
                    try await store.requireVisible(id)
                }
                try Task.checkCancellation()
                switch draft.destination {
                case .teams:
                    guard !leftDuringReview, phase == .active, !store.teamActionInProgress else {
                        throw SharedBridgeError(message: "Return to the app and review your selection.")
                    }
                    store.teamActionInProgress = true
                    defer { store.teamActionInProgress = false }
                    result = try await delivery.send(draft, ids: itemIDs, versions: versions)
                case .clipboard:
                    try await save()
                    result = "Saved to Clipboard"
                case .circle:
                    let outcome = try await sendToCircle()
                    result = outcome.message
                }
            } catch is CancellationError {
                if draft.destination == .circle {
                    problem = "Send cancelled."
                }
            } catch {
                if draft.destination == .clipboard || draft.destination == .circle {
                    problem = error.localizedDescription
                } else {
                    result = error.localizedDescription + "\nCheck history before trying again."
                }
            }
        }
    }

    private func save() async throws {
        for id in ids {
            if descriptionChanged {
                guard let ticket = store.captureTicket(for: id) else {
                    throw SharedBridgeError(message: "The capture ticket has expired.")
                }
                try await draft.saveDescription(id: id, ticket: ticket)
                if ids.count == 1 { originalDescription = draft.trimmedDescription }
            }
            if tagsChanged {
                let existing = clips.first { $0.id == id }?.tags ?? []
                let tags = ids.count == 1 ? draft.tags : existing + draft.tags.filter { !existing.contains($0) }
                guard tags != existing else { continue }
                let response: NativeUpdatedResult = try await NativeCalls.run {
                    try SharedNativeCapture.decode(UniSyncIOSBridge.shared.setTags(id, tags: tags))
                }
                guard response.updated else { throw SharedBridgeError(message: "Tags weren’t updated.") }
            }
        }
    }

    private func sendToCircle() async throws -> CircleShareResult {
        let plan = try draft.circleSharePlan(for: clips, expectedIDs: ids)
        return try await store.sendStoredClipsToCircle(
            plan: plan,
            clips: clips,
            onPhaseChange: { sendProgressText = $0 },
            onOffersStarting: { canCancelSend = false }
        )
    }
}
