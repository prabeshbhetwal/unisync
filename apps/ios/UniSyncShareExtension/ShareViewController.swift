import SwiftUI
import UIKit

@objc(ShareViewController)
final class ShareViewController: UIViewController {
    private let model = ShareExtensionModel()
    private let appearance = UniSyncAppearance()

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
        model.cancelAndCleanup()
        extensionContext?.cancelRequest(withError: NSError(
            domain: NSCocoaErrorDomain,
            code: NSUserCancelledError,
            userInfo: [NSLocalizedDescriptionKey: "Cancelled sharing to UniSync."]
        ))
    }

    private func completeExtension() {
        extensionContext?.completeRequest(returningItems: nil, completionHandler: nil)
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
    @Published var selectedPeerID: String?
    @Published var note = ""
    @Published var tags: [String] = []
    @Published var tagDraft = ""

    let entryID = UUID()
    private let cleanupGuard: StagingCleanupGuard
    private var activeDeliveryTask: Task<Void, Never>?

    init() {
        cleanupGuard = StagingCleanupGuard(entryID: entryID)
    }

    var canSendToPeer: Bool {
        guard let peers = snapshot?.peers, !peers.isEmpty else { return false }
        return items.contains { $0.relativePath != nil }
    }

    var selectedPeer: SharedPeerSummary? {
        snapshot?.peers.first { $0.deviceId == selectedPeerID }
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
                SharedContainerError.appGroupUnavailable.localizedDescription
                    + " Enable App Group \(UniSyncSharedContainer.appGroupIdentifier) for both UniSync and UniSyncShareExtension in signing & capabilities."
            )
            return
        }

        let loadedSnapshot = await Task.detached(priority: .userInitiated) {
            SharedImportQueue.loadRuntimeSnapshot()
        }.value
        snapshot = loadedSnapshot
        if selectedPeerID == nil {
            selectedPeerID = loadedSnapshot?.peers.first(where: \.online)?.deviceId
                ?? loadedSnapshot?.peers.first?.deviceId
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

    func cancelAndCleanup() {
        activeDeliveryTask?.cancel()
        activeDeliveryTask = nil
        cleanupGuard.discardNow()
    }

    func commitAndAttemptDelivery() {
        guard case .ready = phase, !items.isEmpty else { return }

        let chosenDestination: SharedDestination = (destination == .directTransfer && canSendToPeer && selectedPeer != nil)
            ? .directTransfer : .clipboard
        let peer = chosenDestination == .directTransfer ? selectedPeer : nil
        let cleanNote = note.trimmingCharacters(in: .whitespacesAndNewlines)
        let savedName = UniSyncSharedContainer.sharedDefaults()
            .string(forKey: "unisync.deviceName")?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let deviceName = (savedName?.isEmpty == false ? savedName : nil) ?? UIDevice.current.name

        let entry = SharedQueueEntry(
            id: entryID,
            createdAt: Date(),
            destination: chosenDestination,
            targetPeerId: peer?.deviceId,
            targetPeerName: peer?.name,
            note: cleanNote.isEmpty ? nil : cleanNote,
            tags: chosenDestination == .clipboard ? tags : [],
            items: items,
            status: .queued
        )

        phase = .sending("Saving to shared queue…")
        activeDeliveryTask = Task { [weak self] in
            guard let self else { return }
            do {
                try await Task.detached(priority: .userInitiated) {
                    try SharedImportQueue.enqueue(entry)
                }.value
                self.cleanupGuard.markCommitted()
            } catch {
                let feedback = UINotificationFeedbackGenerator()
                feedback.notificationOccurred(.error)
                self.phase = .failed("Could not save shared content to the queue: \(error.localizedDescription)")
                return
            }

            guard !Task.isCancelled else { return }

            let outcome = await self.attemptDirectExtensionDelivery(entry: entry, deviceName: deviceName)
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
    private func attemptDirectExtensionDelivery(
        entry: SharedQueueEntry,
        deviceName: String
    ) async -> ShareOutcomeKind {
        guard UniSyncIOSBridge.shared.available else {
            return .queued(
                title: "Queued for UniSync",
                detail: "Saved to the shared queue. Native peer transport is unavailable in this build; open UniSync to sync."
            )
        }

        guard let profileDir = UniSyncSharedContainer.extensionProfileDirectoryIfInitialized() else {
            return .queued(
                title: "Queued for UniSync",
                detail: "Saved to the shared queue. Open UniSync once to finish App Group profile setup and sync with your Circle."
            )
        }

        phase = .sending("Connecting to your Circle…")

        return await Task.detached(priority: .userInitiated) {
            // Retry briefly in case the host app was just minimized and is finishing releasing ownership.
            var acquiredLock: DataDirOwnerLock?
            var busyDetail: String?
            for attempt in 0..<6 {
                if Task.isCancelled { break }
                do {
                    acquiredLock = try DataDirOwnerLock.tryAcquire(in: profileDir, role: "ios-share-extension")
                    break
                } catch SharedContainerError.lockBusy(let role, let pid) {
                    busyDetail = pid.map { "\(role) (pid \($0))" } ?? role
                    if attempt < 5 {
                        try? await Task.sleep(for: .milliseconds(250))
                    }
                } catch {
                    busyDetail = error.localizedDescription
                    break
                }
            }

            guard let ownerLock = acquiredLock else {
                UniSyncSharedContainer.postQueueChangedNotification()
                let reason = busyDetail.map { "UniSync is currently active in \($0)." } ?? "UniSync is active in another process."
                return ShareOutcomeKind.queued(
                    title: "Queued for UniSync",
                    detail: "\(reason) Your shared content is saved in the durable queue for handoff."
                )
            }

            let bridge = UniSyncIOSBridge.shared
            var engineStarted = false
            defer {
                if engineStarted {
                    _ = bridge.stop()
                }
                ownerLock.release()
            }

            do {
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
                let startResponse = bridge.start(
                    dataDir: profileDir.path,
                    deviceName: deviceName,
                    lowMemory: true
                )
                let _: NativeStart = try SharedNativeCapture.decode(startResponse)
                engineStarted = true
            } catch {
                UniSyncSharedContainer.postQueueChangedNotification()
                return .queued(
                    title: "Queued for UniSync",
                    detail: "Saved to the durable queue. Could not start peer delivery in the Share Sheet: \(error.localizedDescription)"
                )
            }

            switch entry.destination {
            case .clipboard:
                return await Self.deliverClipboardEntry(entry: entry, profileDir: profileDir, bridge: bridge)
            case .directTransfer:
                return await Self.deliverDirectTransferEntry(entry: entry, profileDir: profileDir, bridge: bridge)
            }
        }.value
    }

    private nonisolated static func deliverClipboardEntry(
        entry: SharedQueueEntry,
        profileDir: URL,
        bridge: UniSyncIOSBridge
    ) async -> ShareOutcomeKind {
        guard let claimed = SharedImportQueue.claimEntry(id: entry.id) else {
            return .queued(
                title: "Queued for UniSync",
                detail: "Saved in the UniSync queue and awaiting handoff."
            )
        }

        let captureResult: SharedNativeCapture.CaptureBatchResult
        do {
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
                title: "Queued for UniSync",
                detail: "Saved to the durable queue. Open UniSync to retry import (\(error.localizedDescription))."
            )
        }

        let initialStatus = SharedNativeCapture.decodeStatus(bridge.status())
        let remotePeers = (initialStatus?.peers ?? []).filter { !$0.is_self }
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

        _ = bridge.refreshConnectivity()

        let remotePeerIDs = Set(remotePeers.map(\.device_id))
        var peerNamesByID: [String: String] = Dictionary(uniqueKeysWithValues: remotePeers.map { ($0.device_id, $0.device_name) })
        var allAcknowledged = false
        var acknowledgedDeviceIDs: Set<String> = []

        // Poll durable replica ACKs for EVERY newly captured item ID before claiming delivery.
        let deadline = Date().addingTimeInterval(7.0)
        while Date() < deadline && !Task.isCancelled {
            var everyItemAcked = true
            var unionAcked: Set<String> = []
            for itemID in captureResult.capturedItemIDs {
                if let status: NativeClipboardDeliveryStatus = try? SharedNativeCapture.decode(
                    bridge.clipboardDeliveryStatus(itemID)
                ) {
                    let remoteAcks = status.acknowledged_device_ids.filter { remotePeerIDs.contains($0) || remotePeerIDs.isEmpty }
                    if remoteAcks.isEmpty {
                        everyItemAcked = false
                    } else {
                        unionAcked.formUnion(remoteAcks)
                    }
                } else {
                    everyItemAcked = false
                }
            }
            if everyItemAcked && !unionAcked.isEmpty {
                allAcknowledged = true
                acknowledgedDeviceIDs = unionAcked
                if let refreshed = SharedNativeCapture.decodeStatus(bridge.status()) {
                    for peer in refreshed.peers where !peer.is_self {
                        peerNamesByID[peer.device_id] = peer.device_name
                    }
                }
                break
            }
            try? await Task.sleep(for: .milliseconds(300))
        }

        guard allAcknowledged else {
            return .queued(
                title: "Saved to history · Waiting for a device",
                detail: "Saved to your UniSync clipboard history, but delivery was not acknowledged by a paired device before the Share Sheet timed out. Open UniSync when a device is online to finish syncing."
            )
        }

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

    private nonisolated static func deliverDirectTransferEntry(
        entry: SharedQueueEntry,
        profileDir: URL,
        bridge: UniSyncIOSBridge
    ) async -> ShareOutcomeKind {
        guard let claimed = SharedImportQueue.claimEntry(id: entry.id) else {
            return .queued(
                title: "Queued for UniSync",
                detail: "Saved in the UniSync queue and awaiting handoff."
            )
        }

        let peerName = claimed.targetPeerName ?? "your paired device"
        guard let peerID = claimed.targetPeerId, !peerID.isEmpty else {
            SharedImportQueue.requeueInterrupted(id: claimed.id)
            return .queued(
                title: "Queued for UniSync",
                detail: "Saved in the durable queue. Open UniSync to pick a recipient."
            )
        }

        let stagedFiles: [URL]
        do {
            stagedFiles = try SharedNativeCapture.resolveDirectTransferFiles(for: claimed)
        } catch {
            SharedImportQueue.requeueInterrupted(id: claimed.id)
            return .queued(
                title: "Queued for \(peerName)",
                detail: "Saved in the queue, but the staged files could not be prepared: \(error.localizedDescription)"
            )
        }

        _ = bridge.refreshConnectivity()

        let transferResponse = bridge.sendFiles(
            toPeerId: peerID,
            filePaths: stagedFiles.map(\.path),
            note: claimed.note
        )
        let startedTransfer: NativeFileTransfer
        do {
            startedTransfer = try SharedNativeCapture.decode(transferResponse)
        } catch {
            // Peer unreachable or offline: requeue entry durably for main app handoff.
            SharedImportQueue.requeueInterrupted(id: claimed.id)
            return .queued(
                title: "Queued for \(peerName)",
                detail: "Could not reach \(peerName) from the Share Sheet (\(error.localizedDescription)). Open UniSync when \(peerName) is online to send."
            )
        }

        let deadline = Date().addingTimeInterval(10.0)
        while Date() < deadline && !Task.isCancelled {
            if let list: [NativeFileTransfer] = try? SharedNativeCapture.decode(bridge.listTransfers()),
               let current = list.first(where: { $0.id == startedTransfer.id }) {
                switch current.status {
                case "completed":
                    SharedImportQueue.markCompleted(id: claimed.id)
                    return .delivered(
                        title: "Delivered to \(peerName)",
                        detail: "Sent \(current.total_files) \(current.total_files == 1 ? "file" : "files") directly to \(peerName)."
                    )
                case "declined":
                    SharedImportQueue.markFailed(id: claimed.id, message: "\(peerName) declined the transfer.")
                    return .queued(
                        title: "Transfer Declined",
                        detail: "\(peerName) declined the transfer. You can retry or discard it in UniSync."
                    )
                case "failed", "cancelled":
                    let reason = current.error ?? "Transfer did not finish."
                    SharedImportQueue.requeueInterrupted(id: claimed.id)
                    return .queued(
                        title: "Queued for \(peerName)",
                        detail: "\(reason) Saved in the queue so you can retry from UniSync."
                    )
                default:
                    break
                }
            }
            try? await Task.sleep(for: .milliseconds(350))
        }

        // Extension time budget expired while offered/transferring: cancel transient extension session
        // cleanly and requeue the durable entry so the host app can complete delivery truthfully.
        _ = bridge.cancelTransfer(id: startedTransfer.id, reason: "Extension time limit reached; queued for UniSync app")
        SharedImportQueue.requeueInterrupted(id: claimed.id)
        return .queued(
            title: "Queued for \(peerName)",
            detail: "The transfer did not finish within the Share Sheet's brief execution window. Open UniSync and keep it open to complete delivery to \(peerName)."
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

                        if model.destination == .directTransfer, let peers = model.snapshot?.peers {
                            Picker("Recipient", selection: $model.selectedPeerID) {
                                ForEach(peers) { peer in
                                    Text("\(peer.name) · \(peer.transportTitle)")
                                        .tag(Optional(peer.deviceId))
                                }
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
                                .tint(appearance.accent.onSolid(for: effectiveScheme))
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
                .disabled(isSending || model.items.isEmpty || (model.destination == .directTransfer && model.selectedPeer == nil))
                .accessibilityIdentifier("shareExtension.submit")
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(UniSyncTokens.color("surface.base", effectiveScheme))
        }
    }

    private var primaryActionTitle: String {
        if model.destination == .directTransfer, let peer = model.selectedPeer {
            return "Send to \(peer.name)"
        }
        return "Share to UniSync"
    }

    private var deliveryNotice: String {
        if !model.hasSharedProfile {
            return "UniSync has not initialized the shared App Group profile yet. Sharing will save to the durable queue until you open UniSync."
        }
        if model.destination == .directTransfer, let peer = model.selectedPeer {
            return "Attempts direct encrypted delivery to \(peer.name) now. If \(peer.name) is unreachable or the file needs more time, it stays queued for UniSync."
        }
        if model.snapshot?.hasCircle == true {
            return "Attempts peer sync right away while UniSync is closed. If no paired device connects or UniSync is already active, it stays queued safely."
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
