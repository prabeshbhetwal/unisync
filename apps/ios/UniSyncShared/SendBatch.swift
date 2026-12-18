import Foundation

// MARK: - Recipient Selection Helpers

public enum SendRecipientSelection {
    /// Toggles `peerId` in an ordered selection list without mutating the input.
    public static func toggle(_ selectedIds: [String], peerId: String) -> [String] {
        let trimmed = peerId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return selectedIds }
        if selectedIds.contains(trimmed) {
            return selectedIds.filter { $0 != trimmed }
        }
        return selectedIds + [trimmed]
    }

    /// Preserves order, deduplicates, and prunes peer IDs that are no longer paired.
    /// Never auto-substitutes a different device when a selected peer disappears.
    public static func reconcile(_ chosenIds: [String], validPeerIds: [String]) -> [String] {
        let valid = Set(validPeerIds)
        var seen: Set<String> = []
        var result: [String] = []
        for id in chosenIds where valid.contains(id) {
            if seen.insert(id).inserted {
                result.append(id)
            }
        }
        return result
    }

    /// Selects every paired peer in display order without duplicates.
    public static func selectAll(_ peers: [CirclePeer]) -> [String] {
        var seen: Set<String> = []
        var result: [String] = []
        for peer in peers where seen.insert(peer.deviceId).inserted {
            result.append(peer.deviceId)
        }
        return result
    }

    /// Preserves one-tap single-recipient ergonomics on initial load by pre-selecting
    /// the first online peer (or the first peer if all are offline).
    public static func defaultInitialSelection(from peers: [CirclePeer]) -> [String] {
        if let online = peers.first(where: \.online) {
            return [online.deviceId]
        }
        if let first = peers.first {
            return [first.deviceId]
        }
        return []
    }

    /// Deduplicates requested peer IDs and stably orders online peers before offline or unpaired peers.
    public static func orderedForOffer(_ requestedIds: [String], peers: [CirclePeer]) -> [String] {
        let onlineById = Dictionary(
            peers.map { ($0.deviceId, $0.online) },
            uniquingKeysWith: { first, second in first || second }
        )
        var seen: Set<String> = []
        var online: [String] = []
        var other: [String] = []
        for rawId in requestedIds {
            let id = rawId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty, seen.insert(id).inserted else { continue }
            if onlineById[id] == true {
                online.append(id)
            } else {
                other.append(id)
            }
        }
        return online + other
    }

    /// Formats recipient names consistently across main app, Share Extension, and SharedQueue rows:
    /// 1 peer -> `"MacBook"`, 2 peers -> `"MacBook, Office PC"`, 3+ -> `"MacBook +2 more"`.
    public static func formatRecipientSummary(names: [String]) -> String {
        let cleaned = names
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        switch cleaned.count {
        case 0:
            return ""
        case 1:
            return cleaned[0]
        case 2:
            return "\(cleaned[0]), \(cleaned[1])"
        default:
            return "\(cleaned[0]) +\(cleaned.count - 1) more"
        }
    }
}

// MARK: - Offer Response Classification

public enum SendOfferResponse: Equatable, Sendable {
    case started(NativeFileTransfer)
    case failed(String)
    case unconfirmed(String)

    public static func parse(_ json: String, expectedPeerId: String? = nil) -> SendOfferResponse {
        guard let data = json.data(using: .utf8),
              let result = try? JSONDecoder().decode(NativeResult<NativeFileTransfer>.self, from: data) else {
            return .unconfirmed("The transfer offer status could not be confirmed.")
        }
        if result.unconfirmed == true {
            return .unconfirmed(result.error ?? "The transfer offer was interrupted before confirmation.")
        }
        guard result.ok else {
            return .failed(result.error ?? "Could not start file transfer.")
        }
        guard let transfer = result.data else {
            return .unconfirmed("The transfer started without a confirmed transfer ID.")
        }
        let trimmedId = transfer.transfer_id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedId.isEmpty, trimmedId.lowercased() != "null" else {
            return .unconfirmed("The transfer started without a confirmed transfer ID.")
        }
        if let expectedPeerId, transfer.peer_device_id != expectedPeerId || transfer.direction != "outgoing" {
            return .unconfirmed("The transfer receipt did not match the requested device.")
        }
        return .started(transfer)
    }
}

// MARK: - Multi-Recipient Batch State Model

public enum SendRecipientPhase: Equatable, Hashable, Sendable {
    case preparing
    case offered
    case transferring
    case completed
    case failed(String)
    case declined(String?)
    case cancelled(String?)
    case unconfirmed(String)
    case queuedOffline(UUID)

    public var statusLabel: String {
        switch self {
        case .preparing:
            return "Preparing"
        case .offered:
            return "Waiting"
        case .transferring:
            return "Sending"
        case .completed:
            return "Delivered"
        case .failed:
            return "Failed"
        case .declined:
            return "Declined"
        case .cancelled:
            return "Cancelled"
        case .unconfirmed:
            return "Checking"
        case .queuedOffline:
            return "Queued"
        }
    }

    public var isActive: Bool {
        switch self {
        case .preparing, .offered, .transferring:
            return true
        case .completed, .failed, .declined, .cancelled, .unconfirmed, .queuedOffline:
            return false
        }
    }

    public var isTerminal: Bool {
        switch self {
        case .completed, .failed, .declined, .cancelled:
            return true
        case .preparing, .offered, .transferring, .unconfirmed, .queuedOffline:
            return false
        }
    }

    /// Confirmed retryable terminal failure states. Explicitly FALSE for `.unconfirmed`
    /// so interrupted bridge calls never trigger duplicate offers.
    public var isRetryableFailure: Bool {
        switch self {
        case .failed, .declined, .cancelled:
            return true
        case .preparing, .offered, .transferring, .completed, .unconfirmed, .queuedOffline:
            return false
        }
    }

    public var isUnconfirmed: Bool {
        if case .unconfirmed = self { return true }
        return false
    }

    public var isCompleted: Bool {
        self == .completed
    }

    public static func fromNativeTransfer(_ transfer: NativeFileTransfer) -> SendRecipientPhase {
        switch transfer.status {
        case "offered":
            return .offered
        case "transferring":
            return .transferring
        case "completed":
            return .completed
        case "declined":
            return .declined(transfer.error)
        case "cancelled":
            return .cancelled(transfer.error)
        case "failed":
            return .failed(transfer.error ?? "Transfer failed.")
        default:
            return .offered
        }
    }
}

public struct SendRecipientState: Identifiable, Equatable, Sendable {
    public let peerId: String
    public var peerName: String
    public var platform: String
    public var transferId: String?
    public var phase: SendRecipientPhase
    public var totalFiles: Int
    public var completedFiles: Int
    public var totalBytes: Int64
    public var transferredBytes: Int64
    public var bytesPerSec: Int64
    public var etaSecs: Int64?
    public var currentFile: String?
    public var errorMessage: String?
    public var needsSources: Bool
    public var isPaired: Bool

    public var id: String { peerId }

    public init(
        peerId: String,
        peerName: String,
        platform: String = "",
        transferId: String? = nil,
        phase: SendRecipientPhase = .preparing,
        totalFiles: Int = 0,
        completedFiles: Int = 0,
        totalBytes: Int64 = 0,
        transferredBytes: Int64 = 0,
        bytesPerSec: Int64 = 0,
        etaSecs: Int64? = nil,
        currentFile: String? = nil,
        errorMessage: String? = nil,
        needsSources: Bool = false,
        isPaired: Bool = true
    ) {
        self.peerId = peerId
        self.peerName = peerName
        self.platform = platform
        self.transferId = transferId
        self.phase = phase
        self.totalFiles = totalFiles
        self.completedFiles = completedFiles
        self.totalBytes = totalBytes
        self.transferredBytes = transferredBytes
        self.bytesPerSec = bytesPerSec
        self.etaSecs = etaSecs
        self.currentFile = currentFile
        self.errorMessage = errorMessage
        self.needsSources = needsSources
        self.isPaired = isPaired
    }

    public var progressFraction: Double {
        if phase.isCompleted {
            return 1.0
        }
        guard totalBytes > 0 else {
            return 0.0
        }
        return min(max(Double(transferredBytes) / Double(totalBytes), 0.0), 1.0)
    }

    public var isActive: Bool { phase.isActive }
    public var isTerminal: Bool { phase.isTerminal }

    public var canCancel: Bool {
        transferId != nil && (phase == .offered || phase == .transferring || needsSources)
    }

    public var isRetryEligible: Bool {
        isPaired && phase.isRetryableFailure && !needsSources
    }

    public func canRetry(hasRetainedStage: Bool) -> Bool {
        hasRetainedStage && isRetryEligible
    }

    public mutating func apply(_ transfer: NativeFileTransfer) {
        self.transferId = transfer.transfer_id
        if !transfer.peer_device_name.isEmpty {
            self.peerName = transfer.peer_device_name
        }
        self.phase = SendRecipientPhase.fromNativeTransfer(transfer)
        self.totalFiles = transfer.total_files
        self.completedFiles = transfer.completed_files
        self.totalBytes = transfer.total_bytes
        self.transferredBytes = transfer.transferred_bytes
        self.bytesPerSec = transfer.bytes_per_sec
        self.etaSecs = transfer.eta_secs
        self.currentFile = transfer.current_file
        self.errorMessage = transfer.error
        self.needsSources = transfer.needsSources
    }
}

public struct SendBatchState: Identifiable, Equatable, Sendable {
    public let id: UUID
    public let createdAt: Date
    public var stageDir: URL?
    public var retainToken: UUID?
    public var stagedPaths: [String]
    public var fileNames: [String]
    public var fileCount: Int
    public var totalBytesPerRecipient: Int64
    public var note: String?
    public var skippedUnreadableCount: Int
    public var recipients: [SendRecipientState]

    public init(
        id: UUID = UUID(),
        createdAt: Date = Date(),
        stageDir: URL? = nil,
        retainToken: UUID? = nil,
        stagedPaths: [String] = [],
        fileNames: [String] = [],
        fileCount: Int? = nil,
        totalBytesPerRecipient: Int64 = 0,
        note: String? = nil,
        skippedUnreadableCount: Int = 0,
        recipients: [SendRecipientState]
    ) {
        self.id = id
        self.createdAt = createdAt
        self.stageDir = stageDir
        self.retainToken = retainToken
        self.stagedPaths = stagedPaths
        self.fileNames = fileNames
        self.fileCount = fileCount ?? max(stagedPaths.count, fileNames.count)
        self.totalBytesPerRecipient = max(0, totalBytesPerRecipient)
        self.note = note
        self.skippedUnreadableCount = max(0, skippedUnreadableCount)
        self.recipients = recipients
    }

    public var totalTargets: Int { recipients.count }

    public var completedCount: Int {
        recipients.filter { $0.phase.isCompleted }.count
    }

    public var activeCount: Int {
        recipients.filter { $0.phase.isActive }.count
    }

    public var failedCount: Int {
        recipients.filter { $0.phase.isRetryableFailure }.count
    }

    public var unconfirmedCount: Int {
        recipients.filter { $0.phase.isUnconfirmed }.count
    }

    public var queuedCount: Int {
        recipients.filter {
            if case .queuedOffline = $0.phase { return true }
            return false
        }.count
    }

    public var hasRetainedStage: Bool {
        stageDir != nil && retainToken != nil && !stagedPaths.isEmpty
    }

    public var retryablePeerIds: [String] {
        guard hasRetainedStage else { return [] }
        return recipients.filter(\.isRetryEligible).map(\.peerId)
    }

    public var cancellableTransferIds: [String] {
        recipients.compactMap { $0.canCancel ? $0.transferId : nil }
    }

    public var trackedTransferIds: Set<String> {
        Set(recipients.compactMap(\.transferId))
    }

    public var aggregateTotalBytes: Int64 {
        recipients.reduce(0) { sum, recipient in
            sum + max(0, max(recipient.totalBytes, totalBytesPerRecipient))
        }
    }

    public var aggregateTransferredBytes: Int64 {
        recipients.reduce(0) { sum, recipient in
            let target = max(0, max(recipient.totalBytes, totalBytesPerRecipient))
            if recipient.phase.isCompleted {
                return sum + target
            }
            if recipient.phase == .transferring {
                return sum + min(target, max(0, recipient.transferredBytes))
            }
            return sum
        }
    }

    public var aggregateProgress: Double {
        let total = aggregateTotalBytes
        if total > 0 {
            return min(max(Double(aggregateTransferredBytes) / Double(total), 0.0), 1.0)
        }
        guard totalTargets > 0 else { return 0.0 }
        return min(max(Double(completedCount) / Double(totalTargets), 0.0), 1.0)
    }

    public var aggregateBytesPerSec: Int64 {
        recipients.reduce(0) { sum, recipient in
            sum + (recipient.phase == .transferring ? max(0, recipient.bytesPerSec) : 0)
        }
    }

    public var isFinished: Bool {
        activeCount == 0 && unconfirmedCount == 0
    }

    public var isAllCompleted: Bool {
        totalTargets > 0 && completedCount == totalTargets
    }

    public var needsAnySources: Bool {
        recipients.contains(where: \.needsSources)
    }

    public var fileSummaryLabel: String {
        if fileCount == 1, let first = fileNames.first, !first.isEmpty {
            return first
        }
        return "\(fileCount) \(fileCount == 1 ? "file" : "files")"
    }

    public var targetSummaryBadge: String {
        if totalTargets == 1, let only = recipients.first {
            return only.phase.statusLabel
        }
        return "\(completedCount)/\(totalTargets) delivered"
    }

    public func canRetry(peerId: String) -> Bool {
        guard hasRetainedStage,
              let recipient = recipients.first(where: { $0.peerId == peerId }) else {
            return false
        }
        return recipient.canRetry(hasRetainedStage: true)
    }

    /// Reconciles every recipient in this batch against a live `listTransfers()` snapshot.
    /// Missing transfers are ONLY marked failed when `pairedPeerIds` confirms Circle revocation.
    public mutating func reconcile(with transfers: [NativeFileTransfer], pairedPeerIds: Set<String>?) {
        let byId = Dictionary(
            transfers.map { ($0.transfer_id, $0) },
            uniquingKeysWith: { _, latest in latest }
        )
        for index in recipients.indices {
            if let pairedPeerIds {
                let stillPaired = pairedPeerIds.contains(recipients[index].peerId)
                recipients[index].isPaired = stillPaired
            }
            if let transferId = recipients[index].transferId {
                if let live = byId[transferId], live.direction == "outgoing",
                   live.peer_device_id == recipients[index].peerId {
                    recipients[index].apply(live)
                } else if let pairedPeerIds,
                          !pairedPeerIds.contains(recipients[index].peerId),
                          (!recipients[index].phase.isTerminal || recipients[index].needsSources) {
                    let message = "Device is no longer in your Circle."
                    recipients[index].isPaired = false
                    recipients[index].phase = .failed(message)
                    recipients[index].errorMessage = message
                    recipients[index].needsSources = false
                    recipients[index].bytesPerSec = 0
                    recipients[index].etaSecs = nil
                }
            }
        }
    }
}

// MARK: - Multi-Recipient Offer & Retry Coordinator

public struct SendBatchOfferResult: Equatable, Sendable {
    public let batch: SendBatchState
    public let startedCount: Int
    public let failedPeerIds: [String]
    public let unconfirmedCount: Int
    public let feedbackMessage: String

    /// The durable queue owns every recipient without a native receipt. Never expose
    /// another Retry button in the live batch for those same recipients.
    public var startedBatch: SendBatchState? {
        var started = batch
        started.recipients.removeAll { $0.transferId == nil }
        return started.recipients.isEmpty ? nil : started
    }

    public init(
        batch: SendBatchState,
        startedCount: Int,
        failedPeerIds: [String],
        unconfirmedCount: Int,
        feedbackMessage: String
    ) {
        self.batch = batch
        self.startedCount = startedCount
        self.failedPeerIds = failedPeerIds
        self.unconfirmedCount = unconfirmedCount
        self.feedbackMessage = feedbackMessage
    }
}

public enum SendBatchCoordinator {
    /// Bounded fan-out concurrency matching Android PRO-79 so a slow reconnect does not block
    /// healthy peers or saturate the cooperative pool.
    public static let maxConcurrentOffers = 3

    /// Offers a single staged read-only copy to one or more requested peers concurrently,
    /// binding all started transfers, unconfirmed guards, and optional retry retention pin
    /// atomically to `stageManager`.
    public static func offerToRecipients(
        stage: StagedSendResult,
        requestedPeerIds: [String],
        peers: [CirclePeer],
        note: String?,
        stageManager: SendStageManager = .shared,
        retainBatchPin: Bool = true,
        batchId: UUID = UUID(),
        createdAt: Date = Date(),
        send: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?) async -> String
    ) async -> SendBatchOfferResult {
        // Once staging is complete, run inside an uncancelled Task so every native offer is
        // accounted for and bound to SendStageManager even if the UI view disappears mid-offer.
        await Task {
            let trimmedNote = note?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedNote = (trimmedNote?.isEmpty == false) ? trimmedNote : nil
            let pairedById = Dictionary(
                peers.map { ($0.deviceId, $0) },
                uniquingKeysWith: { first, _ in first }
            )
            let orderedIds = SendRecipientSelection.orderedForOffer(requestedPeerIds, peers: peers)

            guard !stage.stagedPaths.isEmpty else {
                stageManager.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:], waitForIdle: false, retainToken: nil)
                let error = SendStageError.noReadableFiles.localizedDescription
                let recipients = orderedIds.map { id in
                    let peer = pairedById[id]
                    return SendRecipientState(
                        peerId: id,
                        peerName: peer?.name ?? "Unpaired device",
                        platform: peer?.platform ?? "",
                        phase: .failed(error),
                        totalFiles: 0,
                        totalBytes: 0,
                        errorMessage: error,
                        isPaired: peer != nil
                    )
                }
                let batch = SendBatchState(
                    id: batchId,
                    createdAt: createdAt,
                    stageDir: nil,
                    retainToken: nil,
                    stagedPaths: [],
                    fileNames: stage.fileNames,
                    fileCount: 0,
                    totalBytesPerRecipient: 0,
                    note: resolvedNote,
                    skippedUnreadableCount: stage.failedCount,
                    recipients: recipients
                )
                return SendBatchOfferResult(
                    batch: batch,
                    startedCount: 0,
                    failedPeerIds: orderedIds,
                    unconfirmedCount: 0,
                    feedbackMessage: error
                )
            }

            let validPeerIds = orderedIds.filter { pairedById[$0] != nil }
            let responsesByPeer = await fanOutOffers(
                peerIds: validPeerIds,
                filePaths: stage.stagedPaths,
                note: resolvedNote,
                send: send
            )

            var peersByTransfer: [String: String] = [:]
            var failedPeerIds: [String] = []
            var retryableFailedIds: [String] = []
            var unconfirmedCount = 0
            var recipients: [SendRecipientState] = []

            for peerId in orderedIds {
                guard let peer = pairedById[peerId] else {
                    let message = "Device is no longer paired."
                    failedPeerIds.append(peerId)
                    recipients.append(SendRecipientState(
                        peerId: peerId,
                        peerName: "Unpaired device",
                        platform: "",
                        phase: .failed(message),
                        totalFiles: stage.stagedPaths.count,
                        totalBytes: stage.totalBytes,
                        errorMessage: message,
                        isPaired: false
                    ))
                    continue
                }

                let response = responsesByPeer[peerId] ?? .unconfirmed("The transfer offer status could not be confirmed.")
                switch response {
                case .started(let transfer):
                    peersByTransfer[transfer.transfer_id] = peerId
                    var recipient = SendRecipientState(
                        peerId: peerId,
                        peerName: peer.name,
                        platform: peer.platform,
                        totalFiles: stage.stagedPaths.count,
                        totalBytes: stage.totalBytes
                    )
                    recipient.apply(transfer)
                    recipients.append(recipient)

                case .failed(let reason):
                    failedPeerIds.append(peerId)
                    retryableFailedIds.append(peerId)
                    recipients.append(SendRecipientState(
                        peerId: peerId,
                        peerName: peer.name,
                        platform: peer.platform,
                        phase: .failed(reason),
                        totalFiles: stage.stagedPaths.count,
                        totalBytes: stage.totalBytes,
                        errorMessage: reason
                    ))

                case .unconfirmed(let reason):
                    unconfirmedCount += 1
                    recipients.append(SendRecipientState(
                        peerId: peerId,
                        peerName: peer.name,
                        platform: peer.platform,
                        phase: .unconfirmed(reason),
                        totalFiles: stage.stagedPaths.count,
                        totalBytes: stage.totalBytes,
                        errorMessage: reason
                    ))
                }
            }

            let shouldPinBatch = retainBatchPin && (!peersByTransfer.isEmpty || !retryableFailedIds.isEmpty || unconfirmedCount > 0)
            let retainToken: UUID? = shouldPinBatch ? UUID() : nil
            let waitForIdle = unconfirmedCount > 0

            stageManager.bindOrDiscard(
                stageDir: stage.stageDir,
                peersByTransfer: peersByTransfer,
                waitForIdle: waitForIdle,
                retainToken: retainToken
            )

            let keepsStage = !peersByTransfer.isEmpty || waitForIdle || retainToken != nil
            let batch = SendBatchState(
                id: batchId,
                createdAt: createdAt,
                stageDir: keepsStage ? stage.stageDir : nil,
                retainToken: retainToken,
                stagedPaths: stage.stagedPaths,
                fileNames: stage.fileNames,
                fileCount: stage.stagedPaths.count,
                totalBytesPerRecipient: stage.totalBytes,
                note: resolvedNote,
                skippedUnreadableCount: stage.failedCount,
                recipients: recipients
            )

            let feedback = buildFeedbackMessage(
                startedCount: peersByTransfer.count,
                failedPeerIds: failedPeerIds,
                unconfirmedCount: unconfirmedCount,
                skippedUnreadableCount: stage.failedCount,
                peerNamesById: pairedById.mapValues(\.name)
            )

            return SendBatchOfferResult(
                batch: batch,
                startedCount: peersByTransfer.count,
                failedPeerIds: failedPeerIds,
                unconfirmedCount: unconfirmedCount,
                feedbackMessage: feedback
            )
        }.value
    }

    /// Retries a single eligible failed/declined/cancelled recipient in `batch` using the batch's
    /// retained staged files without re-picking or affecting any other recipient.
    public static func retryRecipient(
        batch: SendBatchState,
        peerId: String,
        peers: [CirclePeer],
        stageManager: SendStageManager = .shared,
        send: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?) async -> String
    ) async -> SendBatchState {
        await retryRecipients(
            batch: batch,
            peerIds: [peerId],
            peers: peers,
            stageManager: stageManager,
            send: send
        )
    }

    /// Retries one or more eligible recipients in `batch` with bounded concurrency (max 3),
    /// acquiring temporary `SendStageManager` pins per offer so concurrent cleanup sweeps cannot
    /// delete the staged files mid-retry. Unconfirmed and completed recipients are never retried.
    public static func retryRecipients(
        batch: SendBatchState,
        peerIds: [String],
        peers: [CirclePeer],
        stageManager: SendStageManager = .shared,
        send: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?) async -> String
    ) async -> SendBatchState {
        await Task {
            var updated = batch
            guard let stageDir = updated.stageDir, updated.hasRetainedStage else {
                return updated
            }

            let eligibleRequested = SendRecipientSelection.orderedForOffer(peerIds, peers: peers)
                .filter { updated.canRetry(peerId: $0) }
            guard !eligibleRequested.isEmpty else {
                return updated
            }

            let pairedById = Dictionary(
                peers.map { ($0.deviceId, $0) },
                uniquingKeysWith: { first, _ in first }
            )

            // A surviving directory alone does not guarantee every selected file is still present.
            let root = stageDir.resolvingSymlinksInPath().standardizedFileURL
            guard updated.stagedPaths.allSatisfy({ path in
                let url = URL(fileURLWithPath: path)
                return url.resolvingSymlinksInPath().deletingLastPathComponent().standardizedFileURL.path == root.path
                    && FileManager.default.isReadableFile(atPath: path)
            }) else {
                if let token = updated.retainToken {
                    stageManager.releaseRetainToken(token, for: stageDir)
                }
                updated.stageDir = nil
                updated.retainToken = nil
                for index in updated.recipients.indices where eligibleRequested.contains(updated.recipients[index].peerId) {
                    let message = "Staged files are no longer available. Pick files again to resend."
                    updated.recipients[index].phase = .failed(message)
                    updated.recipients[index].errorMessage = message
                }
                return updated
            }
            var pendingTokens: [(peerId: String, peer: CirclePeer, token: UUID)] = []
            var stageUnavailable = false

            for peerId in eligibleRequested {
                guard let idx = updated.recipients.firstIndex(where: { $0.peerId == peerId }) else { continue }
                guard let peer = pairedById[peerId] else {
                    let message = "Device is no longer paired."
                    updated.recipients[idx].isPaired = false
                    updated.recipients[idx].phase = .failed(message)
                    updated.recipients[idx].errorMessage = message
                    updated.recipients[idx].needsSources = false
                    continue
                }
                guard let tempToken = stageManager.beginRetryOffer(stageDir: stageDir) else {
                    stageUnavailable = true
                    let message = "Staged files are no longer available. Pick files again to resend."
                    updated.recipients[idx].phase = .failed(message)
                    updated.recipients[idx].errorMessage = message
                    updated.recipients[idx].needsSources = false
                    continue
                }
                pendingTokens.append((peerId: peerId, peer: peer, token: tempToken))
            }

            if stageUnavailable && pendingTokens.isEmpty {
                updated.stageDir = nil
                updated.retainToken = nil
                return updated
            }

            let retryResults = await fanOutOffers(
                peerIds: pendingTokens.map { $0.peerId },
                filePaths: updated.stagedPaths,
                note: updated.note,
                send: send
            )
            for (peerId, peer, token) in pendingTokens {
                let response = retryResults[peerId] ?? .unconfirmed("The offer could not be confirmed.")
                let startedId: String?
                let waitForIdle: Bool
                switch response {
                case .started(let transfer):
                    startedId = transfer.transfer_id
                    waitForIdle = false
                case .failed:
                    startedId = nil
                    waitForIdle = false
                case .unconfirmed:
                    startedId = nil
                    waitForIdle = true
                }
                stageManager.finishRetryOffer(
                    stageDir: stageDir, tempToken: token, transferId: startedId,
                    peerId: peerId, waitForIdle: waitForIdle
                )
                guard let idx = updated.recipients.firstIndex(where: { $0.peerId == peerId }) else { continue }
                updated.recipients[idx].peerName = peer.name
                updated.recipients[idx].platform = peer.platform

                switch response {
                case .started(let transfer):
                    updated.recipients[idx].apply(transfer)

                case .failed(let reason):
                    updated.recipients[idx].transferId = nil
                    updated.recipients[idx].phase = .failed(reason)
                    updated.recipients[idx].errorMessage = reason
                    updated.recipients[idx].needsSources = false
                    updated.recipients[idx].bytesPerSec = 0
                    updated.recipients[idx].etaSecs = nil

                case .unconfirmed(let reason):
                    updated.recipients[idx].transferId = nil
                    updated.recipients[idx].phase = .unconfirmed(reason)
                    updated.recipients[idx].errorMessage = reason
                    updated.recipients[idx].needsSources = false
                    updated.recipients[idx].bytesPerSec = 0
                    updated.recipients[idx].etaSecs = nil
                }
            }

            return updated
        }.value
    }

    // MARK: - Internal bounded fan-out helpers

    private static func fanOutOffers(
        peerIds: [String],
        filePaths: [String],
        note: String?,
        send: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?) async -> String
    ) async -> [String: SendOfferResponse] {
        guard !peerIds.isEmpty else { return [:] }
        var results: [String: SendOfferResponse] = [:]
        var nextIndex = 0

        await withTaskGroup(of: (String, SendOfferResponse).self) { group in
            let initialCount = min(maxConcurrentOffers, peerIds.count)
            while nextIndex < initialCount {
                let peerId = peerIds[nextIndex]
                nextIndex += 1
                group.addTask {
                    let raw = await send(peerId, filePaths, note)
                    return (peerId, SendOfferResponse.parse(raw, expectedPeerId: peerId))
                }
            }

            for await (peerId, response) in group {
                results[peerId] = response
                if nextIndex < peerIds.count {
                    let nextPeerId = peerIds[nextIndex]
                    nextIndex += 1
                    group.addTask {
                        let raw = await send(nextPeerId, filePaths, note)
                        return (nextPeerId, SendOfferResponse.parse(raw, expectedPeerId: nextPeerId))
                    }
                }
            }
        }
        return results
    }

    private static func buildFeedbackMessage(
        startedCount: Int,
        failedPeerIds: [String],
        unconfirmedCount: Int,
        skippedUnreadableCount: Int,
        peerNamesById: [String: String]
    ) -> String {
        var parts: [String] = []
        if startedCount > 0 {
            parts.append(
                startedCount == 1
                    ? "Started sending to 1 device"
                    : "Started sending to \(startedCount) devices"
            )
        }
        if !failedPeerIds.isEmpty {
            let names = failedPeerIds.map { peerNamesById[$0] ?? "Unpaired device" }
            parts.append("Couldn't send to \(names.joined(separator: ", "))")
        }
        if unconfirmedCount > 0 {
            parts.append("Check active transfers before retrying")
        }
        if skippedUnreadableCount > 0 {
            parts.append(
                "Skipped \(skippedUnreadableCount) unreadable \(skippedUnreadableCount == 1 ? "file" : "files")"
            )
        }
        return parts.joined(separator: ". ")
    }
}
