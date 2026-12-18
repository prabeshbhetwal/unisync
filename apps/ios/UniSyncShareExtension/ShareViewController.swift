import SwiftUI
import UIKit

@objc(ShareViewController)
final class ShareViewController: UIViewController {
    private let model = ShareExtensionModel()
    private let appearance = UniSyncAppearance()
    private var finishing = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemGroupedBackground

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
        Task { await model.load(extensionItems: items) }
    }

    private func cancelExtension() {
        guard !finishing else { return }
        finishing = true
        let delivery = model.cancelAndCleanup()
        Task {
            // The host can suspend us immediately after cancelRequest. Release the profile first.
            await delivery?.value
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
        if !finishing && (isBeingDismissed || isMovingFromParent) { model.cancelAndCleanup() }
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
    @Published private(set) var snapshot: SharedRuntimeSnapshot?
    @Published var destination: SharedDestination = .clipboard
    @Published var selectedPeerIDs: [String] = []
    @Published private(set) var hasExplicitPeerSelection = false
    @Published var note = ""
    @Published var tags: [String] = []
    @Published var tagDraft = ""

    let entryID = UUID()
    private let cleanupGuard: StagingCleanupGuard
    private var activeDeliveryTask: Task<Void, Never>?

    init() {
        cleanupGuard = StagingCleanupGuard(entryID: entryID)
    }

    var availablePeers: [SharedPeerSummary] {
        snapshot?.peers ?? []
    }

    var isSaving: Bool {
        if case .sending = phase { return destination == .directTransfer }
        return false
    }

    var canSendToPeer: Bool {
        guard !availablePeers.isEmpty else { return false }
        return !items.isEmpty && items.allSatisfy { $0.relativePath != nil }
    }

    var selectedPeers: [SharedPeerSummary] {
        let peersByID = Dictionary(availablePeers.map { ($0.deviceId, $0) }, uniquingKeysWith: { first, _ in first })
        return selectedPeerIDs.compactMap { peersByID[$0] }
    }

    var allPeersSelected: Bool {
        !availablePeers.isEmpty && selectedPeers.count == availablePeers.count
    }

    func isPeerSelected(_ peerID: String) -> Bool {
        selectedPeerIDs.contains(peerID)
    }

    func togglePeerSelection(_ peerID: String) {
        hasExplicitPeerSelection = true
        selectedPeerIDs = SendRecipientSelection.toggle(selectedPeerIDs, peerId: peerID)
    }

    func selectAllPeers() {
        hasExplicitPeerSelection = true
        selectedPeerIDs = availablePeers.map(\.deviceId)
    }

    func clearPeerSelection() {
        hasExplicitPeerSelection = true
        selectedPeerIDs = []
    }

    var totalBytes: Int64 {
        items.reduce(0) { $0 + max(0, $1.byteSize) }
    }

    var hasSharedProfile: Bool {
        UniSyncSharedContainer.extensionProfileDirectoryIfInitialized() != nil
    }

    func load(extensionItems: [NSExtensionItem]) async {
        guard UniSyncSharedContainer.isAvailable else {
            phase = .failed(
                "Sharing from other apps is unavailable right now. Open UniSync directly to share or paste."
            )
            return
        }

        let loadedSnapshot = await Task.detached(priority: .userInitiated) {
            SharedImportQueue.loadRuntimeSnapshot()
        }.value
        snapshot = loadedSnapshot
        let loadedPeers = loadedSnapshot?.peers ?? []
        if !hasExplicitPeerSelection && selectedPeerIDs.isEmpty {
            if let initialPeerID = loadedPeers.first(where: \.online)?.deviceId ?? loadedPeers.first?.deviceId {
                selectedPeerIDs = [initialPeerID]
            }
        } else {
            selectedPeerIDs = SendRecipientSelection.reconcile(
                selectedPeerIDs,
                validPeerIds: loadedPeers.map(\.deviceId)
            )
        }

        do {
            let stagingDir = try SharedImportQueue.createStagingDirectory(for: entryID)
            cleanupGuard.markCreated()
            let extracted = try await SharedItemExtractor.extract(
                from: extensionItems,
                stagingFilesDirectory: stagingDir
            )
            items = extracted
            if !canSendToPeer { destination = .clipboard }
            phase = .ready
        } catch {
            cleanupGuard.discardNow()
            phase = .failed(error.localizedDescription)
        }
    }

    func addTag() {
        let cleaned = tagDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !cleaned.isEmpty && !tags.contains(cleaned) {
            tags.append(cleaned)
        }
        tagDraft = ""
    }

    func removeTag(_ value: String) {
        tags.removeAll { $0 == value }
    }

    @discardableResult
    func cancelAndCleanup() -> Task<Void, Never>? {
        activeDeliveryTask?.cancel()
        cleanupGuard.discardNow()
        return activeDeliveryTask
    }

    func commitAndAttemptDelivery() {
        guard case .ready = phase, !items.isEmpty else { return }

        let chosenRecipients = selectedPeers.map { SharedTransferRecipient(deviceId: $0.deviceId, name: $0.name) }
        let chosenDestination = destination
        if chosenDestination == .directTransfer {
            guard canSendToPeer, !chosenRecipients.isEmpty, chosenRecipients.count == selectedPeerIDs.count else {
                phase = .failed("Select the files and recipient devices again.")
                return
            }
        }
        let entryRecipients = chosenDestination == .directTransfer ? chosenRecipients : []
        let cleanNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        let savedName = UniSyncSharedContainer.sharedDefaults()
            .string(forKey: "unisync.deviceName")?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let deviceName = (savedName?.isEmpty == false ? savedName : nil) ?? UIDevice.current.name

        let entry = SharedQueueEntry(
            id: entryID,
            createdAt: Date(),
            destination: chosenDestination,
            targetRecipients: entryRecipients,
            requiresSendConfirmation: chosenDestination == .directTransfer,
            note: cleanNote.isEmpty ? nil : cleanNote,
            tags: chosenDestination == .clipboard ? tags : [],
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
                    try SharedImportQueue.enqueue(entry)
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
                    detail: "Open File Transfers in UniSync to review the recipients and send."
                ))
                return
            }

            let outcome = await self.attemptClipboardDelivery(entry: entry, deviceName: deviceName)
            guard !Task.isCancelled else { return }

            let feedback = UINotificationFeedbackGenerator()
            switch outcome {
            case .delivered:
                feedback.notificationOccurred(.success)
            case .queued:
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
            // Retry briefly in case the host app was just minimized and is finishing releasing ownership.
            var acquiredLock: DataDirOwnerLock?
            for attempt in 0..<6 {
                if Task.isCancelled { break }
                do {
                    acquiredLock = try DataDirOwnerLock.tryAcquire(in: profileDir, role: "ios-share-extension")
                    break
                } catch SharedContainerError.lockBusy {
                    if attempt < 5 {
                        try? await Task.sleep(for: .milliseconds(250))
                    }
                } catch {
                    break
                }
            }

            guard let ownerLock = acquiredLock else {
                UniSyncSharedContainer.postQueueChangedNotification()
                return ShareOutcomeKind.queued(
                    title: "Sent to UniSync",
                    detail: "UniSync is already open. Your shared item has been handed off to sync."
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
                _ = bridge.registerSharedKeychainVault()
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
        var peerNamesByID: [String: String] = Dictionary(uniqueKeysWithValues: remotePeers.map { ($0.device_id, $0.device_name) })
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
                                .disabled(model.isSaving)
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
        case .queued(let t, let d):
            isDelivered = false
            title = t
            detail = d
        }

        return VStack(spacing: 16) {
            Image(systemName: isDelivered ? "checkmark.circle.fill" : "clock.badge.checkmark")
                .font(.largeTitle)
                .imageScale(.large)
                .foregroundStyle(
                    UniSyncTokens.color(isDelivered ? "status.success.fg" : "status.warning.fg", effectiveScheme)
                )
                .accessibilityHidden(true)
            Text(title)
                .font(.title3.weight(.semibold))
                .multilineTextAlignment(.center)
            Text(detail)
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

    private var readyForm: some View {
        let isSending: Bool
        let sendingLabel: String
        if case .sending(let label) = model.phase {
            isSending = true
            sendingLabel = label
        } else {
            isSending = false
            sendingLabel = ""
        }

        return VStack(spacing: 0) {
            Form {
                Section("Shared Content") {
                    ForEach(model.items) { item in
                        ShareAttachmentRow(item: item, thumbnail: model.thumbnailImage(for: item))
                    }
                    if model.items.count > 1 {
                        LabeledContent(
                            "Total",
                            value: "\(model.items.count) items · \(ByteCountFormatter.string(fromByteCount: model.totalBytes, countStyle: .file))"
                        )
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                    }
                }

                if model.canSendToPeer {
                    Section("Destination") {
                        Picker("Destination", selection: $model.destination) {
                            Label("Clipboard & Circle", systemImage: "doc.on.clipboard")
                                .tag(SharedDestination.clipboard)
                            Label("Send to Device", systemImage: "paperplane")
                                .tag(SharedDestination.directTransfer)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()

                        if model.destination == .directTransfer {
                            let peers = model.availablePeers
                            HStack {
                                Text("Recipients · \(model.selectedPeers.count) selected")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                Spacer()
                                if peers.count > 1 {
                                    Button(model.allPeersSelected ? "Clear all" : "Select all") {
                                        if model.allPeersSelected {
                                            model.clearPeerSelection()
                                        } else {
                                            model.selectAllPeers()
                                        }
                                    }
                                    .font(.caption.weight(.semibold))
                                    .buttonStyle(.borderless)
                                    .frame(minHeight: 44)
                                }
                            }

                            ForEach(peers) { peer in
                                let selected = model.isPeerSelected(peer.deviceId)
                                Button {
                                    model.togglePeerSelection(peer.deviceId)
                                } label: {
                                    HStack(spacing: 12) {
                                        Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                            .font(.title3)
                                            .foregroundStyle(
                                                selected
                                                    ? appearance.accent.solid(for: effectiveScheme)
                                                    : UniSyncTokens.color("text.tertiary", effectiveScheme)
                                            )
                                            .accessibilityHidden(true)

                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(peer.name)
                                                .font(.body.weight(selected ? .semibold : .regular))
                                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                            HStack(spacing: 6) {
                                                Circle()
                                                    .fill(
                                                        peer.online
                                                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                                            : UniSyncTokens.color("text.disabled", effectiveScheme)
                                                    )
                                                    .frame(width: 6, height: 6)
                                                Text(peer.transportTitle)
                                                    .font(.caption)
                                                    .foregroundStyle(.secondary)
                                            }
                                        }
                                        Spacer()
                                    }
                                    .frame(minHeight: 44)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("\(peer.name), \(peer.transportTitle)")
                                .accessibilityAddTraits(selected ? .isSelected : [])
                            }

                            TextField("Optional note", text: $model.note, axis: .vertical)
                        }
                    }
                }

                if model.destination == .clipboard {
                    Section("Tags (Optional)") {
                        if !model.tags.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(model.tags, id: \.self) { tag in
                                        Button {
                                            model.removeTag(tag)
                                        } label: {
                                            Label(tag, systemImage: "xmark.circle.fill")
                                                .font(.caption.weight(.medium))
                                                .padding(.horizontal, 10)
                                                .padding(.vertical, 6)
                                                .background(.tint.opacity(0.14), in: Capsule())
                                        }
                                        .buttonStyle(.plain)
                                        .frame(minHeight: 44)
                                        .accessibilityLabel("Remove tag \(tag)")
                                    }
                                }
                            }
                        }
                        HStack {
                            TextField("Add tag", text: $model.tagDraft)
                                .textInputAutocapitalization(.never)
                                .submitLabel(.done)
                                .onSubmit { model.addTag() }
                            Button("Add") { model.addTag() }
                                .disabled(model.tagDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                .frame(minHeight: 44)
                        }
                    }
                }

                Section {
                    Label {
                        Text(deliveryNotice)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } icon: {
                        Image(systemName: model.hasSharedProfile ? "antenna.radiowaves.left.and.right" : "clock.badge.checkmark")
                            .foregroundStyle(.tint)
                            .accessibilityHidden(true)
                    }
                }
            }
            .scrollContentBackground(.hidden)
            .background(UniSyncTokens.color("surface.canvas", effectiveScheme))
            .disabled(isSending)

            VStack(spacing: 8) {
                Button {
                    model.commitAndAttemptDelivery()
                } label: {
                    if isSending {
                        HStack(spacing: 8) {
                            ProgressView()
                                .tint(UniSyncTokens.color("text.secondary", effectiveScheme))
                            Text(sendingLabel)
                        }
                        .frame(maxWidth: .infinity)
                    } else {
                        Label(
                            primaryActionTitle,
                            systemImage: model.destination == .directTransfer ? "paperplane.fill" : "square.and.arrow.up.on.square.fill"
                        )
                        .font(.headline)
                        .frame(maxWidth: .infinity)
                    }
                }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme, fullWidth: true))
                .disabled(isSending || model.items.isEmpty || (model.destination == .directTransfer && model.selectedPeers.isEmpty))
                .accessibilityIdentifier("shareExtension.submit")
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(UniSyncTokens.color("surface.base", effectiveScheme))
        }
    }

    private var primaryActionTitle: String {
        if model.destination == .directTransfer {
            let count = model.selectedPeers.count
            if count == 0 {
                return "Choose recipients"
            }
            if count == 1, let peer = model.selectedPeers.first {
                return "Queue for \(peer.name)"
            }
            return "Queue for \(count) devices"
        }
        return "Share to UniSync"
    }

    private var deliveryNotice: String {
        if !model.hasSharedProfile {
            return "Open UniSync once to finish setup. Shared items will wait safely until you do."
        }
        if model.destination == .directTransfer {
            let count = model.selectedPeers.count
            if count == 0 {
                return "Select one or more paired devices to send these files."
            }
            return "Your files stay on this device until you confirm the send in UniSync."
        }
        if model.items.contains(where: { $0.relativePath != nil }) && !model.canSendToPeer {
            return "This saves to Clipboard and syncs with your Circle. To send directly, share files only and choose a paired device."
        }
        if model.snapshot?.hasCircle == true {
            return "Syncs right away while UniSync is closed, or waits safely until a paired device is online."
        }
        return "Saves directly to UniSync Clipboard history. Pair a device in UniSync to sync across your Circle."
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
