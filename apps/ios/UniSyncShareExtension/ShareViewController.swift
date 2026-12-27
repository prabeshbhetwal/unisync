import SwiftUI
import UIKit

@objc(ShareViewController)
final class ShareViewController: UIViewController {
    private let model = ShareExtensionModel()
    private let appearance = UniSyncAppearance()
    private var finishing = false

    override func viewDidLoad() {
        super.viewDidLoad()
        NotificationCenter.default.addObserver(self, selector: #selector(hostDidEnterBackground),
                                               name: .NSExtensionHostDidEnterBackground, object: nil)
        view.backgroundColor = .systemGroupedBackground
        preferredContentSize = CGSize(width: 0, height: 460)
        sheetPresentationController?.detents = [.medium(), .large()]
        sheetPresentationController?.prefersGrabberVisible = true

        let rootView = ShareExtensionRootView(
            model: model,
            appearance: appearance,
            onCancel: { [weak self] in self?.cancelExtension() },
            onFinish: { [weak self] in self?.completeExtension() }
        )

        let hosting = UIHostingController(rootView: rootView)
        addChild(hosting)
        hosting.view.translatesAutoresizingMaskIntoConstraints = false
        hosting.view.backgroundColor = .clear
        view.addSubview(hosting.view)
        NSLayoutConstraint.activate([
            hosting.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            hosting.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            hosting.view.topAnchor.constraint(equalTo: view.topAnchor),
            hosting.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        hosting.didMove(toParent: self)

        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        model.load(extensionItems: items)
    }

    @objc private func hostDidEnterBackground(_ notification: Notification) {
        // Covers directory refresh, team sends and the clipboard engine, independent of SwiftUI scenes.
        if model.isSaving { cancelExtension() }
    }

    private func cancelExtension() {
        guard !finishing else { return }
        finishing = true
        let delivery = model.cancelAndCleanup()
        Task {
            // The host can suspend us immediately after cancelRequest. Release the profile first.
            await delivery.value
            extensionContext?.cancelRequest(withError: NSError(
                domain: NSCocoaErrorDomain,
                code: NSUserCancelledError,
                userInfo: [NSLocalizedDescriptionKey: "Cancelled sharing to UniSync."]
            ))
        }
    }

    private func completeExtension() {
        guard !finishing else { return }
        finishing = true
        extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
    }

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if !finishing && (isBeingDismissed || isMovingFromParent) { cancelExtension() }
    }
}

/// Nonisolated cleanup guard so uncommitted Share Extension staging files are always removed on deinit.
private final class StagingCleanupGuard: @unchecked Sendable {
    private let lock = NSLock()
    private let entryID: UUID
    private var active = false

    init(entryID: UUID) {
        self.entryID = entryID
    }

    func markCreated() {
        lock.lock()
        active = true
        lock.unlock()
    }

    func markCommitted() {
        lock.lock()
        active = false
        lock.unlock()
    }

    func discardNow() {
        lock.lock()
        let shouldRemove = active
        active = false
        lock.unlock()
        if shouldRemove {
            SharedImportQueue.discardStagingDirectory(for: entryID)
        }
    }

    deinit {
        discardNow()
    }
}

enum ShareOutcomeKind: Equatable, Sendable {
    case delivered(title: String, detail: String)
    case queued(title: String, detail: String)
    case teamResult(String)
}

@MainActor
final class ShareExtensionModel: ObservableObject {
    enum Phase: Equatable {
        case loading
        case ready
        case sending(String)
        case finished(ShareOutcomeKind)
        case failed(String)
    }

    @Published private(set) var phase: Phase = .loading
    @Published private(set) var items: [SharedAttachmentItem] = []
    /// Set when some attachments could not be read, so the person knows before sending the rest.
    @Published private(set) var extractionNotice: String?
    @Published private(set) var snapshot: SharedRuntimeSnapshot?
    @Published var draft = MultiTeamShareState(undoSeconds: MultiTeamShareState.extensionUndoSeconds)
    @Published private(set) var teams: [ShareTeam] = []
    @Published private(set) var teamStatus: String? = "Loading teams…"
    @Published private(set) var loadingTeams = false
    let delivery = MultiTeamDelivery()

    let entryID = UUID()
    private let cleanupGuard: StagingCleanupGuard
    private var activeDeliveryTask: Task<Void, Never>?
    private var closing = false

    init() {
        cleanupGuard = StagingCleanupGuard(entryID: entryID)
    }

    var availablePeers: [SharedPeerSummary] {
        snapshot?.peers ?? []
    }

    var isSaving: Bool {
        if case .sending = phase { return true }
        return loadingTeams
    }

    var canSubmit: Bool {
        guard !closing, phase == .ready, !items.isEmpty, activeDeliveryTask == nil else { return false }
        switch draft.destination {
        case .clipboard: return true
        case .circle:
            return !draft.devices.isEmpty && draft.devices.isSubset(of: Set(availablePeers.map(\.id)))
        case .teams: return teamStatus == nil && draft.recipientCount > 0
        }
    }

    private var deviceName: String {
        let saved = UniSyncSharedContainer.sharedDefaults().string(forKey: "unisync.deviceName")?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return saved.flatMap { $0.isEmpty ? nil : $0 } ?? UIDevice.current.name
    }

    func load(extensionItems: [NSExtensionItem]) {
        activeDeliveryTask = Task {
            defer { activeDeliveryTask = nil }
            await extract(extensionItems: extensionItems)
        }
    }

    private func extract(extensionItems: [NSExtensionItem]) async {
        guard UniSyncSharedContainer.isAvailable else {
            phase = .failed(
                "Sharing from other apps is unavailable right now. Open UniSync directly to share or paste."
            )
            return
        }

        let loadedSnapshot = await Task.detached(priority: .userInitiated) {
            SharedImportQueue.loadRuntimeSnapshot()
        }.value
        guard !Task.isCancelled else { return }
        snapshot = loadedSnapshot
        do {
            let stagingDir = try SharedImportQueue.createStagingDirectory(for: entryID)
            cleanupGuard.markCreated()
            let extracted = try await SharedItemExtractor.extract(
                from: extensionItems,
                stagingFilesDirectory: stagingDir
            )
            try Task.checkCancellation()
            items = extracted.items
            extractionNotice = extracted.notice
            phase = .ready
        } catch {
            cleanupGuard.discardNow()
            phase = .failed(error.localizedDescription)
        }
    }

    // Count startup, capture and review against the host's 4.75s retry window.
    // Reserve two seconds for native shutdown. Never poll while editing the draft.
    private func withTeamEngine<T: Sendable>(_ action: @MainActor (URL, ContinuousClock.Instant) async throws -> T) async throws -> T {
        guard let profile = UniSyncSharedContainer.extensionProfileDirectoryIfInitialized(),
              UniSyncIOSBridge.shared.available else {
            throw SharedBridgeError(message: "Open UniSync to finish setup first.")
        }
        let name = deviceName
        let lock = try await DataDirOwnerLock.acquireForShareExtension(in: profile)
        let deadline = ContinuousClock.now + .milliseconds(2500)
        let result: Result<T, Error>
        do {
            try Task.checkCancellation()
            try await Task.detached(priority: .userInitiated) {
                let bridge = UniSyncIOSBridge.shared
                guard bridge.registerSharedKeychainVault() else {
                    throw SharedBridgeError(message: "UniSync can’t reach the Keychain. Unlock your iPhone and try again.")
                }
                if let receipt = UniSyncSharedContainer.loadMigrationReceipt(in: profile), !receipt.referencesRebased {
                    throw SharedBridgeError(message: "Open UniSync to finish updating your shared profile.")
                }
                let _: NativeStart = try SharedNativeCapture.decode(
                    bridge.start(dataDir: profile.path, deviceName: name, lowMemory: true))
            }.value
            try Task.checkCancellation()
            guard ContinuousClock.now < deadline else { throw CancellationError() }
            result = .success(try await action(profile, deadline))
        } catch { result = .failure(error) }
        await Task.detached {
            _ = UniSyncIOSBridge.shared.stop()
            lock.release()
        }.value
        return try result.get()
    }

    func loadTeams() {
        guard !closing, activeDeliveryTask == nil, phase == .ready else { return }
        loadingTeams = true
        teamStatus = "Loading teams…"
        activeDeliveryTask = Task {
            defer {
                activeDeliveryTask = nil
                loadingTeams = false
            }
            do {
                teams = try await withTeamEngine { _, _ in try await ShareTeam.load() }
                draft.prune(against: teams)
                teamStatus = nil
            } catch is CancellationError {
                teamStatus = "Loading teams timed out. Try refreshing again."
            } catch {
                teamStatus = "Couldn’t load teams. Wait for UniSync to finish using the shared profile and retry."
            }
        }
    }

    private func sendTeams() {
        let entry = SharedQueueEntry(id: entryID, items: items)
        let reviewed = draft
        phase = .sending("Preparing clips…")
        activeDeliveryTask = Task { [self] in
            defer {
                cleanupGuard.discardNow()
                activeDeliveryTask = nil
            }
            do {
                let outcome = try await withTeamEngine { profile, deadline in
                    let batch = try await Task.detached(priority: .userInitiated) {
                        try SharedNativeCapture.captureClipboardEntry(entry, profileDirectory: profile)
                    }.value
                    let ids = batch.capturedItemIDs.map { $0.uuidString.lowercased() }
                    guard batch.allCaptured else {
                        throw SharedBridgeError(message: "Some items were protected or already captured. Review them in UniSync.")
                    }
                    try Task.checkCancellation()
                    guard ContinuousClock.now < deadline else { throw CancellationError() }
                    let versions = try await delivery.review(ids)
                    return try await delivery.send(reviewed, ids: ids, versions: versions, engineDeadline: deadline)
                }
                phase = .finished(.teamResult(outcome))
            } catch is CancellationError {
                phase = .failed("Sharing timed out. Check Clipboard and team history in UniSync before retrying.")
            } catch {
                phase = .failed(error.localizedDescription + " Check Clipboard and team history before retrying.")
            }
        }
    }

    func cancelAndCleanup() -> Task<Void, Never> {
        closing = true
        delivery.undo()
        let active = activeDeliveryTask
        active?.cancel()
        return Task { [cleanupGuard] in
            await active?.value
            cleanupGuard.discardNow()
        }
    }

    func commitAndAttemptDelivery() {
        guard canSubmit else { return }
        if draft.destination == .teams {
            sendTeams()
            return
        }
        let chosenDestination: SharedDestination = draft.destination == .circle ? .directTransfer : .clipboard
        let entryRecipients = chosenDestination == .directTransfer
            ? availablePeers.filter { draft.devices.contains($0.id) }.map { SharedTransferRecipient(deviceId: $0.id, name: $0.name) }
            : []
        let cleanNote = draft.circleNote.trimmingCharacters(in: .whitespacesAndNewlines)
        let deviceName = self.deviceName

        let entry = SharedQueueEntry(
            id: entryID,
            createdAt: Date(),
            destination: chosenDestination,
            targetRecipients: entryRecipients,
            requiresSendConfirmation: chosenDestination == .directTransfer,
            note: chosenDestination == .directTransfer && !cleanNote.isEmpty ? cleanNote : nil,
            clipboardDescription: chosenDestination == .clipboard ? draft.clipboardDescription : nil,
            tags: chosenDestination == .clipboard ? draft.tags : [],
            items: items,
            status: .queued
        )

        phase = .sending("Saving to UniSync…")
        // The writer owns cleanup from this point, even if dismissal races the detached write.
        cleanupGuard.markCommitted()
        activeDeliveryTask = Task { [self] in
            defer { activeDeliveryTask = nil }
            do {
                try await Task.detached(priority: .userInitiated) {
                    var staged = entry
                    if entry.destination == .directTransfer {
                        staged.items = try SharedImportQueue.stageTextTransfers(entry)
                    }
                    try SharedImportQueue.enqueue(staged)
                }.value
            } catch {
                SharedImportQueue.discardStagingDirectory(for: entry.id)
                guard !Task.isCancelled else { return }
                let feedback = UINotificationFeedbackGenerator()
                feedback.notificationOccurred(.error)
                self.phase = .failed("Could not save shared content to the queue: \(error.localizedDescription)")
                return
            }

            guard !Task.isCancelled else { return }

            // Direct transfers can outlive the extension. Only the host may start a file offer.
            if entry.destination == .directTransfer {
                UINotificationFeedbackGenerator().notificationOccurred(.success)
                self.phase = .finished(.queued(
                    title: "Queued for \(entry.recipientSummaryLabel ?? "your devices")",
                    detail: "Not sent yet. Open UniSync and tap Send files in Transfers."
                ))
                return
            }

            let outcome = await self.attemptClipboardDelivery(entry: entry, deviceName: deviceName)
            guard !Task.isCancelled else { return }

            let feedback = UINotificationFeedbackGenerator()
            switch outcome {
            case .delivered:
                feedback.notificationOccurred(.success)
            case .queued, .teamResult:
                feedback.notificationOccurred(.warning)
            }
            self.phase = .finished(outcome)
        }
    }

    /// Attempts brief user-authorised P2P delivery on the shared App Group profile under `DataDirOwnerLock`.
    ///
    /// Never mutates the profile concurrently with the host app, never creates a conflicting identity before
    /// pre-upgrade migration, always stops the engine and releases `instance.lock` before returning, and
    /// truthfully reports `Queued` whenever no owner lock or reachable peer is available.
    private func attemptClipboardDelivery(
        entry: SharedQueueEntry,
        deviceName: String
    ) async -> ShareOutcomeKind {
        guard UniSyncIOSBridge.shared.available else {
            return .queued(
                title: "Saved for UniSync",
                detail: "Open UniSync to finish syncing with your devices."
            )
        }

        guard let profileDir = UniSyncSharedContainer.extensionProfileDirectoryIfInitialized() else {
            return .queued(
                title: "Saved for UniSync",
                detail: "Open UniSync once to finish setup and sync with your devices."
            )
        }

        phase = .sending("Connecting to your Circle…")

        let delivery = Task.detached(priority: .userInitiated) {
            guard let ownerLock = try? await DataDirOwnerLock.acquireForShareExtension(in: profileDir) else {
                UniSyncSharedContainer.postQueueChangedNotification()
                return ShareOutcomeKind.queued(
                    title: "Saved for UniSync",
                    detail: "Open UniSync if this item is still waiting to sync."
                )
            }

            let bridge = UniSyncIOSBridge.shared
            // The host retries for 4.75s. Reserve time for Rust's 2s runtime shutdown.
            let deadline = ContinuousClock.now + .milliseconds(2500)
            var engineStarted = false
            defer {
                if engineStarted {
                    _ = bridge.stop()
                }
                ownerLock.release()
            }

            do {
                try Task.checkCancellation()
                guard bridge.registerSharedKeychainVault() else {
                    throw SharedBridgeError(message: "The Keychain is unavailable.")
                }
                if let receipt = UniSyncSharedContainer.loadMigrationReceipt(in: profileDir),
                   !receipt.referencesRebased {
                    let rebaseResponse = bridge.rebaseClipboardPaths(
                        oldDir: receipt.legacyProfilePath,
                        sharedDir: receipt.sharedProfilePath
                    )
                    if let _: NativeRebasePathsResult = try? SharedNativeCapture.decode(rebaseResponse) {
                        UniSyncSharedContainer.markMigrationReferencesRebased(in: profileDir)
                    }
                }
                try Task.checkCancellation()
                let startResponse = bridge.start(
                    dataDir: profileDir.path,
                    deviceName: deviceName,
                    lowMemory: true
                )
                let _: NativeStart = try SharedNativeCapture.decode(startResponse)
                engineStarted = true
                try Task.checkCancellation()
            } catch {
                UniSyncSharedContainer.postQueueChangedNotification()
                return .queued(
                    title: "Saved for UniSync",
                    detail: "Saved safely. Open UniSync to finish syncing."
                )
            }

            return await Self.deliverClipboardEntry(entry: entry, profileDir: profileDir, bridge: bridge, deadline: deadline)
        }
        return await withTaskCancellationHandler {
            await delivery.value
        } onCancel: {
            delivery.cancel()
        }
    }

    private nonisolated static func deliverClipboardEntry(
        entry: SharedQueueEntry,
        profileDir: URL,
        bridge: UniSyncIOSBridge,
        deadline: ContinuousClock.Instant
    ) async -> ShareOutcomeKind {
        guard !Task.isCancelled, ContinuousClock.now < deadline,
              let claimed = SharedImportQueue.claimEntry(id: entry.id) else {
            return .queued(
                title: "Queued for UniSync",
                detail: "Saved in the UniSync queue and awaiting handoff."
            )
        }

        let captureResult: SharedNativeCapture.CaptureBatchResult
        do {
            try Task.checkCancellation()
            captureResult = try SharedNativeCapture.captureClipboardEntry(
                claimed,
                profileDirectory: profileDir,
                bridge: bridge
            )
            do { try await captureResult.applyDescription(claimed.clipboardDescription) }
            catch {
                SharedImportQueue.markCompleted(id: claimed.id)
                return .queued(title: "Saved without description", detail: error.localizedDescription)
            }
            // The item is now durably stored in unisync.db; remove the redundant queue copy.
            SharedImportQueue.markCompleted(id: claimed.id)
        } catch {
            SharedImportQueue.requeueInterrupted(id: claimed.id)
            return .queued(
                title: "Saved for UniSync",
                detail: "Saved safely. Open UniSync to retry."
            )
        }

        let unconfirmed = ShareOutcomeKind.queued(
            title: "Saved to history",
            detail: "Delivery could not be confirmed. Open UniSync to check sync status."
        )
        guard !Task.isCancelled, ContinuousClock.now < deadline,
              let initialStatus = SharedNativeCapture.decodeStatus(bridge.status()) else { return unconfirmed }
        let remotePeers = initialStatus.peers.filter { !$0.is_self }
        if remotePeers.isEmpty {
            return .queued(
                title: "Saved to history · Waiting for a device",
                detail: "Saved to UniSync history on this device. Pair a device in UniSync to sync across your Circle."
            )
        }

        guard !captureResult.capturedItemIDs.isEmpty else {
            return .queued(
                title: "Saved to history",
                detail: "This content was already present in your UniSync clipboard history."
            )
        }

        guard !Task.isCancelled, ContinuousClock.now < deadline else { return unconfirmed }
        _ = bridge.refreshConnectivity()

        let remotePeerIDs = Set(remotePeers.map(\.device_id))
        var peerNamesByID: [String: String] = Dictionary(
            remotePeers.map { ($0.device_id, $0.device_name) }, uniquingKeysWith: { _, latest in latest })
        var acknowledgedDeviceIDs: Set<String> = []

        // Poll durable replica ACKs for EVERY newly captured item ID before claiming delivery.
        while ContinuousClock.now < deadline && !Task.isCancelled {
            var everyItemAcked = true
            var unionAcked: Set<String> = []
            for itemID in captureResult.capturedItemIDs {
                guard !Task.isCancelled, ContinuousClock.now < deadline else { return unconfirmed }
                guard let status: NativeClipboardDeliveryStatus = try? SharedNativeCapture.decode(
                    captureResult.deliveryStatus(itemID, bridge: bridge)
                ) else { return unconfirmed }
                let remoteAcks = status.acknowledged_device_ids.filter { remotePeerIDs.contains($0) }
                if remoteAcks.isEmpty { everyItemAcked = false }
                unionAcked.formUnion(remoteAcks)
            }
            if everyItemAcked && !unionAcked.isEmpty {
                acknowledgedDeviceIDs = unionAcked
                if let refreshed = SharedNativeCapture.decodeStatus(bridge.status()) {
                    for peer in refreshed.peers where !peer.is_self {
                        peerNamesByID[peer.device_id] = peer.device_name
                    }
                }
                break
            }
            try? await Task.sleep(until: min(deadline, ContinuousClock.now + .milliseconds(300)), clock: .continuous)
        }

        guard !acknowledgedDeviceIDs.isEmpty else { return unconfirmed }

        let names = acknowledgedDeviceIDs
            .map { peerNamesByID[$0] ?? String($0.prefix(8)) }
            .sorted()
            .joined(separator: ", ")
        if captureResult.hasBinaryAttachments {
            return .delivered(
                title: "Shared to UniSync Circle",
                detail: "Acknowledged by \(names). Large attachments download on demand while UniSync is open."
            )
        }
        return .delivered(
            title: "Shared to UniSync Circle",
            detail: "Delivery confirmed by \(names)."
        )
    }

    func thumbnailImage(for item: SharedAttachmentItem) -> UIImage? {
        guard let rel = item.thumbnailRelativePath,
              let url = SharedImportQueue.resolveFileURL(entryID: entryID, relativePath: rel) else {
            return nil
        }
        return UIImage(contentsOfFile: url.path)
    }
}

private struct ShareExtensionRootView: View {
    @ObservedObject var model: ShareExtensionModel
    @ObservedObject var appearance: UniSyncAppearance
    let onCancel: () -> Void
    let onFinish: () -> Void
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme {
        appearance.effectiveScheme(for: scheme)
    }

    var body: some View {
        NavigationStack {
            content
                .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
                .navigationTitle("UniSync")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        if case .finished = model.phase {
                            EmptyView()
                        } else {
                            Button("Cancel", action: onCancel)
                                .disabled(model.isSaving && !model.loadingTeams)
                        }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        if case .finished = model.phase {
                            Button("Done", action: onFinish)
                        }
                    }
                }
        }
        .preferredColorScheme(appearance.colorScheme)
        .tint(appearance.accent.solid(for: effectiveScheme))
    }

    @ViewBuilder
    private var content: some View {
        switch model.phase {
        case .loading:
            VStack(spacing: 16) {
                ProgressView()
                Text("Preparing shared content…")
                    .font(.headline)
                Text("Large photos and videos are staged safely without loading them into memory.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)

        case .failed(let message):
            VStack(spacing: 16) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.largeTitle)
                    .foregroundStyle(UniSyncTokens.color("status.warning.fg", effectiveScheme))
                    .accessibilityHidden(true)
                Text("Could Not Share to UniSync")
                    .font(.headline)
                Text(message)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                Button("Close", action: onCancel)
                    .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
            }
            .padding(24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)

        case .finished(let outcome):
            outcomeView(outcome)

        case .ready, .sending:
            readyForm
        }
    }

    private func outcomeView(_ outcome: ShareOutcomeKind) -> some View {
        let isDelivered: Bool
        let title: String
        let detail: String
        switch outcome {
        case .delivered(let t, let d):
            isDelivered = true
            title = t
            detail = d
        case .teamResult(let message):
            isDelivered = false
            title = "Team send"
            detail = message
        case .queued(let t, let d):
            isDelivered = false
            title = t
            detail = d
        }

        return VStack(spacing: 16) {
            Image(systemName: isDelivered ? "checkmark.circle.fill" : "info.circle")
                .font(.largeTitle)
                .imageScale(.large)
                .foregroundStyle(
                    UniSyncTokens.color(isDelivered ? "status.success.fg" : "status.warning.fg", effectiveScheme)
                )
                .accessibilityHidden(true)
            Text(title)
                .font(.title3.weight(.semibold))
                .multilineTextAlignment(.center)
            ScrollView {
                Text(detail)
                    .font(.subheadline)
                    .multilineTextAlignment(.center)
            }
                .frame(maxHeight: 220)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
            Button("Done", action: onFinish)
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            if isDelivered {
                try? await Task.sleep(for: .milliseconds(1600))
                if !Task.isCancelled { onFinish() }
            }
        }
    }

    @State private var confirmingTeams = false

    private var readyForm: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(model.items) { item in
                        ShareAttachmentRow(item: item, thumbnail: model.thumbnailImage(for: item))
                    }
                    if let notice = model.extractionNotice {
                        Label(notice, systemImage: "exclamationmark.triangle")
                    }
                    ShareDestinationFields(draft: $model.draft, peers: model.availablePeers,
                                           teams: model.teams, teamStatus: model.teamStatus,
                                           reloadingTeams: model.loadingTeams, reloadTeams: model.loadTeams,
                                           clipboardTitle: "All my devices", collapsesDetails: true)
                    switch model.draft.destination {
                    case .clipboard:
                        Text("This is saved to your clipboard history and follows your personal sync rules. A description stays private.")
                    case .circle:
                        Text("Review in Transfers before sending. Shared text becomes a .txt file.")
                    case .teams:
                        Text("UniSync saves these items to Clipboard first. Your personal sync rules apply. Undo only cancels the team send.")
                    }
                }
                .font(.subheadline)
                .padding()
                .disabled(model.isSaving)
            }
            if case .sending(let label) = model.phase {
                ShareProgress(delivery: model.delivery, fallback: label)
            } else {
                Button {
                    if model.draft.destination == .teams { confirmingTeams = true }
                    else { model.commitAndAttemptDelivery() }
                } label: {
                    Text(actionTitle).frame(maxWidth: .infinity, minHeight: 36)
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                .disabled(!model.canSubmit)
                .padding()
            }
        }
        .interactiveDismissDisabled(model.isSaving)
        .onChange(of: model.draft.destination, initial: true) { _, destination in
            if destination == .teams && model.teams.isEmpty { model.loadTeams() }
        }
        .confirmationDialog("Save to Clipboard and send to \(model.draft.recipientCount) team recipients?",
                            isPresented: $confirmingTeams, titleVisibility: .visible) {
            Button("Save and send") { model.commitAndAttemptDelivery() }
        } message: {
            Text("Your personal sync rules apply. You have one second to undo the team send.")
        }
    }

    private var actionTitle: String {
        switch model.draft.destination {
        case .clipboard: "Send"
        case .circle: "Queue for \(model.draft.devices.count) \(model.draft.devices.count == 1 ? "device" : "devices")"
        case .teams: "Review team send"
        }
    }
}

private struct ShareAttachmentRow: View {
    let item: SharedAttachmentItem
    let thumbnail: UIImage?

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            if let thumbnail {
                Image(uiImage: thumbnail)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 52, height: 52)
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityHidden(true)
            } else {
                Image(systemName: item.kind.symbol)
                    .font(.title3)
                    .foregroundStyle(.tint)
                    .frame(width: 40, height: 40)
                    .background(.tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityHidden(true)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text(item.kind.title)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text(item.displayTitle)
                    .font(.body)
                    .lineLimit(4)
                if item.relativePath != nil && item.byteSize > 0 {
                    Text(ByteCountFormatter.string(fromByteCount: item.byteSize, countStyle: .file))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .padding(.vertical, 4)
    }
}
