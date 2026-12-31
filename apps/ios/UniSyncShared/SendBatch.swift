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
    case unconfirmed(String, attemptID: String? = nil)

    public static func parse(_ json: String, expectedPeerId: String? = nil) -> SendOfferResponse {
        guard let data = json.data(using: .utf8),
              let result = try? JSONDecoder().decode(NativeResult<NativeFileTransfer>.self, from: data) else {
            return .unconfirmed("The transfer offer status could not be confirmed.")
        }
        if result.unconfirmed == true {
            // An attempt ID identifies a later receipt. It does not confirm a send.
            let id = !result.ok && result.data == nil
                ? result.attempt_id.flatMap { UUID(uuidString: $0)?.uuidString.lowercased() } : nil
            return .unconfirmed(result.error ?? "The transfer offer was interrupted before confirmation.", attemptID: id)
        }
        guard result.ok else {
            if result.data != nil || result.attempt_id != nil {
                return .unconfirmed("The transfer offer status could not be confirmed.")
            }
            return .failed(result.error ?? "Could not start file transfer.")
        }
        guard result.attempt_id == nil, let transfer = result.data else {
            return .unconfirmed("The transfer started without a confirmed transfer ID.")
        }
        let trimmedId = transfer.transfer_id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedId.isEmpty, trimmedId == transfer.transfer_id, trimmedId.lowercased() != "null" else {
            return .unconfirmed("The transfer started without a confirmed transfer ID.")
        }
        guard transfer.direction == "outgoing", expectedPeerId == nil || transfer.peer_device_id == expectedPeerId else {
            return .unconfirmed("The transfer receipt did not match the requested device.")
        }
        guard transfer.isActive || transfer.isTerminal else {
            return .unconfirmed("The transfer status is unknown.", attemptID: trimmedId)
        }
        return .started(transfer)
    }
}

// MARK: - Multi-Recipient Batch State Model

/// Match direction and peer before considering status. An incoming transfer
/// in the same refresh must never shadow an outgoing offer or own its files.
struct OutgoingReceipts {
    private let byID: [String: [NativeFileTransfer]]

    init(_ transfers: [NativeFileTransfer]) {
        byID = Dictionary(grouping: transfers.filter { $0.direction == "outgoing" }, by: \.transfer_id)
    }

    func receipt(_ id: String, peer: String) -> NativeFileTransfer? {
        guard let matches = byID[id]?.filter({ $0.peer_device_id == peer }), matches.count == 1 else { return nil }
        return matches.first
    }
}

public enum SendRecipientPhase: Equatable, Hashable, Sendable, Codable {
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
            return .unconfirmed("The transfer status is unknown.")
        }
    }
}

public struct SendRecipientState: Identifiable, Equatable, Sendable, Codable {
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
    /// Companion text clip IDs that still need confirmation for a mixed Circle share.
    /// Kept separate from the file manifest and omitted on older, completed-text, and
    /// file-only batches.
    public var pendingTextItemIDs: [UUID]?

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
        isPaired: Bool = true,
        pendingTextItemIDs: [UUID]? = nil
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
        self.pendingTextItemIDs = Self.normalizePendingTextItemIDs(pendingTextItemIDs)
    }

    public static func normalizePendingTextItemIDs(_ ids: [UUID]?) -> [UUID]? {
        guard let ids, !ids.isEmpty else { return nil }
        let normalized = SendBatchState.normalizeSourceItemIDs(ids)
        return normalized.isEmpty ? nil : normalized
    }

    public var normalizedPendingTextItemIDs: [UUID] {
        Self.normalizePendingTextItemIDs(pendingTextItemIDs) ?? []
    }

    public var hasPendingText: Bool {
        !normalizedPendingTextItemIDs.isEmpty
    }

    /// True only when an outgoing file offer has a confirmed native transfer ID and is
    /// offered, transferring, or completed. Explicitly false for `.failed`, `.declined`,
    /// `.cancelled`, `.unconfirmed`, `.preparing`, and `.queuedOffline`.
    public var hasConfirmedFileOffer: Bool {
        guard let transferId, !transferId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return false
        }
        switch phase {
        case .offered, .transferring, .completed:
            return true
        case .preparing, .failed, .declined, .cancelled, .unconfirmed, .queuedOffline:
            return false
        }
    }

    /// Companion text can be retried on its own (without resending files or requiring
    /// staged files) only once the recipient is paired and its file offer is confirmed.
    public var canRetryPendingText: Bool {
        isPaired && hasPendingText && hasConfirmedFileOffer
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
        // Cancel marks a known transfer locally. A missing receipt during
        // unpairing is already demoted to an unconfirmed, non-cancellable offer.
        transferId != nil && (phase == .offered || phase == .transferring || needsSources)
    }

    public var showsUnpaired: Bool {
        !isPaired && (phase.isUnconfirmed || phase.isActive || needsSources || hasPendingText)
    }

    /// An outstanding native offer can be neither safe to repeat nor ready for its companion text.
    fileprivate var requiresTransferCheck: Bool {
        phase.isUnconfirmed || (needsSources && !hasConfirmedFileOffer) || (!isPaired && hasConfirmedFileOffer)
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

public struct SendBatchState: Identifiable, Equatable, Sendable, Codable {
    public let id: UUID
    public let createdAt: Date
    public var stageDir: URL?
    public var retainToken: UUID?
    public var stagedPaths: [String]
    /// Source clipboard clip UUIDs for explicit stored-clip sends, preserved across retries and persistence
    /// so Rust core re-runs Space and recipient checks on every offer attempt. Empty for external file sends.
    public var sourceItemIDs: [UUID]
    public var fileNames: [String]
    public var fileCount: Int
    public var totalBytesPerRecipient: Int64
    public var note: String?
    public var skippedUnreadableCount: Int
    public var recipients: [SendRecipientState]

    enum CodingKeys: String, CodingKey {
        case id
        case createdAt
        case stageDir
        case retainToken
        case stagedPaths
        case sourceItemIDs
        case fileNames
        case fileCount
        case totalBytesPerRecipient
        case note
        case skippedUnreadableCount
        case recipients
    }

    public init(
        id: UUID = UUID(),
        createdAt: Date = Date(),
        stageDir: URL? = nil,
        retainToken: UUID? = nil,
        stagedPaths: [String] = [],
        sourceItemIDs: [UUID] = [],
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
        self.sourceItemIDs = Self.normalizeSourceItemIDs(sourceItemIDs)
        self.fileNames = fileNames
        self.fileCount = fileCount ?? max(stagedPaths.count, fileNames.count)
        self.totalBytesPerRecipient = max(0, totalBytesPerRecipient)
        self.note = note
        self.skippedUnreadableCount = max(0, skippedUnreadableCount)
        self.recipients = recipients
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try container.decode(UUID.self, forKey: .id)
        self.createdAt = try container.decode(Date.self, forKey: .createdAt)
        self.stageDir = try container.decodeIfPresent(URL.self, forKey: .stageDir)
        self.retainToken = try container.decodeIfPresent(UUID.self, forKey: .retainToken)
        self.stagedPaths = try container.decodeIfPresent([String].self, forKey: .stagedPaths) ?? []
        self.sourceItemIDs = Self.normalizeSourceItemIDs(
            try container.decodeIfPresent([UUID].self, forKey: .sourceItemIDs) ?? []
        )
        self.fileNames = try container.decodeIfPresent([String].self, forKey: .fileNames) ?? []
        let fallbackCount = max(self.stagedPaths.count, self.fileNames.count)
        self.fileCount = try container.decodeIfPresent(Int.self, forKey: .fileCount) ?? fallbackCount
        self.totalBytesPerRecipient = max(0, try container.decodeIfPresent(Int64.self, forKey: .totalBytesPerRecipient) ?? 0)
        self.note = try container.decodeIfPresent(String.self, forKey: .note)
        self.skippedUnreadableCount = max(0, try container.decodeIfPresent(Int.self, forKey: .skippedUnreadableCount) ?? 0)
        self.recipients = try container.decode([SendRecipientState].self, forKey: .recipients)
    }

    public var hasSourceItemRestrictions: Bool {
        !sourceItemIDs.isEmpty
    }

    static func normalizeSourceItemIDs(_ ids: [UUID]) -> [UUID] {
        var seen = Set<UUID>()
        return ids.filter { seen.insert($0).inserted }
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

    public var retryableTextPeerIds: [String] {
        recipients.filter(\.canRetryPendingText).map(\.peerId)
    }

    public var retryableAnyPeerIds: [String] {
        var seen = Set<String>()
        return (retryablePeerIds + retryableTextPeerIds).filter { seen.insert($0).inserted }
    }

    public var hasPendingText: Bool {
        recipients.contains(where: \.hasPendingText)
    }

    public var pendingTextCount: Int {
        recipients.reduce(0) { $0 + $1.normalizedPendingTextItemIDs.count }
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
            if only.showsUnpaired { return "Unpaired" }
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

    public func canRetryPendingText(peerId: String) -> Bool {
        recipients.first(where: { $0.peerId == peerId })?.canRetryPendingText ?? false
    }

    public func canRetryAny(peerId: String) -> Bool {
        canRetry(peerId: peerId) || canRetryPendingText(peerId: peerId)
    }

    /// Splits requested peer IDs into file-offer retries vs text-only retries.
    /// Text-only retries never resend files and never require retained staged files;
    /// failed/unconfirmed/unpaired offers are never placed in `textOnlyPeerIds`.
    public func partitionRetryPeerIds(_ requestedPeerIds: [String]) -> (filePeerIds: [String], textOnlyPeerIds: [String]) {
        var seen = Set<String>()
        var filePeerIds: [String] = []
        var textOnlyPeerIds: [String] = []
        for rawPeerId in requestedPeerIds {
            let peerId = rawPeerId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !peerId.isEmpty, seen.insert(peerId).inserted else { continue }
            if canRetry(peerId: peerId) {
                filePeerIds.append(peerId)
            } else if canRetryPendingText(peerId: peerId) {
                textOnlyPeerIds.append(peerId)
            }
        }
        return (filePeerIds, textOnlyPeerIds)
    }

    /// Returns the paired, confirmed recipients with missing companion text for `peerIds`.
    public func confirmedTextRetryTargets(
        for peerIds: [String]
    ) -> [(peerId: String, transferId: String, itemIDs: [UUID])] {
        var seen = Set<String>()
        var targets: [(peerId: String, transferId: String, itemIDs: [UUID])] = []
        for rawPeerId in peerIds {
            let peerId = rawPeerId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !peerId.isEmpty, seen.insert(peerId).inserted,
                  let recipient = recipients.first(where: { $0.peerId == peerId }),
                  recipient.canRetryPendingText,
                  let transferId = recipient.transferId else {
                continue
            }
            targets.append((peerId, transferId, recipient.normalizedPendingTextItemIDs))
        }
        return targets
    }

    /// Updates the remaining unconfirmed companion text clip IDs for a recipient.
    /// Passing an empty list clears `pendingTextItemIDs` so completed-text and file-only
    /// batches omit the field on encoding.
    @discardableResult
    public mutating func setPendingTextItemIDs(
        _ itemIDs: [UUID],
        forPeer peerId: String,
        expectedTransferId: String? = nil
    ) -> Bool {
        guard let index = recipients.firstIndex(where: { recipient in
            guard recipient.peerId == peerId else { return false }
            if let expectedTransferId {
                return recipient.transferId == expectedTransferId
            }
            return true
        }) else {
            return false
        }
        recipients[index].pendingTextItemIDs = SendRecipientState.normalizePendingTextItemIDs(itemIDs)
        return true
    }

    /// Reconciles every recipient in this batch against a live `listTransfers()` snapshot.
    /// Losing a pairing cannot establish the outcome of an outstanding native offer.
    public mutating func reconcile(with transfers: [NativeFileTransfer], pairedPeerIds: Set<String>?) {
        let receipts = OutgoingReceipts(transfers)
        for index in recipients.indices {
            if let pairedPeerIds {
                let stillPaired = pairedPeerIds.contains(recipients[index].peerId)
                recipients[index].isPaired = stillPaired
            }
            if let transferId = recipients[index].transferId,
               let live = receipts.receipt(transferId, peer: recipients[index].peerId) {
                recipients[index].apply(live)
            } else if !recipients[index].isPaired, !recipients[index].phase.isUnconfirmed,
                      (!recipients[index].phase.isTerminal || recipients[index].needsSources) {
                let hasAttempt = recipients[index].transferId != nil
                let message = hasAttempt ? "The transfer could not be confirmed." : "That device is no longer paired."
                recipients[index].phase = hasAttempt ? .unconfirmed(message) : .failed(message)
                recipients[index].errorMessage = message
                recipients[index].needsSources = false
                recipients[index].bytesPerSec = 0
                recipients[index].etaSecs = nil
            }
        }
    }
}

// MARK: - Multi-Recipient Offer & Retry Coordinator

/// Persist just the identities needed to retry missing companion text. Names,
/// notes, file paths and clipboard contents stay out of this checkpoint.
struct CompanionTextCheckpoint: Hashable, Sendable, Codable {
    let batchID: UUID
    let createdAt: Date
    let transferID: String
    let peerID: String
    let itemIDs: [UUID]

    static func capture(_ batches: [SendBatchState]) -> [Self] {
        batches.flatMap { batch in
            batch.recipients.compactMap { recipient -> Self? in
                guard let transferID = recipient.transferId, recipient.hasPendingText,
                      recipient.phase.isUnconfirmed || recipient.hasConfirmedFileOffer || recipient.needsSources
                else { return nil }
                return Self(batchID: batch.id, createdAt: batch.createdAt, transferID: transferID,
                            peerID: recipient.peerId, itemIDs: recipient.normalizedPendingTextItemIDs)
            }
        }
    }

    func matches(_ receipt: NativeFileTransfer) -> Bool {
        receipt.transfer_id == transferID && receipt.direction == "outgoing" &&
            receipt.peer_device_id == peerID &&
            (receipt.isActive || receipt.status == "completed" || receipt.needsSources)
    }

    /// Recovery only restores the Retry text action for an exact authorized
    /// receipt. It never starts a transfer or sends anything on launch.
    static func restore(_ entries: [Self], transfers: [NativeFileTransfer], paired: Set<String>?) -> [SendBatchState] {
        let live = OutgoingReceipts(transfers)
        var seen = Set<String>()
        var batches: [SendBatchState] = []
        for entry in entries {
            guard let receipt = live.receipt(entry.transferID, peer: entry.peerID), entry.matches(receipt),
                  paired?.contains(entry.peerID) == true,
                  !entry.itemIDs.isEmpty, seen.insert(entry.transferID).inserted else { continue }
            var recipient = SendRecipientState(peerId: entry.peerID, peerName: receipt.peer_device_name,
                                               pendingTextItemIDs: entry.itemIDs)
            recipient.apply(receipt)
            if let idx = batches.firstIndex(where: { $0.id == entry.batchID }) {
                batches[idx].recipients.append(recipient)
            } else {
                batches.append(SendBatchState(id: entry.batchID, createdAt: entry.createdAt,
                    fileCount: receipt.total_files, totalBytesPerRecipient: receipt.total_bytes,
                    recipients: [recipient]))
            }
        }
        return batches
    }
}

/// A launch snapshot may arrive before the engine has recovered every receipt.
/// Keep outstanding identities separate from the batches already on screen.
struct CompanionTextRecovery {
    private var waiting: [CompanionTextCheckpoint]
    private var saved: [CompanionTextCheckpoint]
    private var missingSince: [CompanionTextCheckpoint: Date] = [:]

    init(_ entries: [CompanionTextCheckpoint]) {
        waiting = entries
        saved = entries
    }

    mutating func restore(into batches: inout [SendBatchState], transfers: [NativeFileTransfer],
                          paired: Set<String>?, now: Date = Date()) {
        guard !waiting.isEmpty else { return }
        let restored = CompanionTextCheckpoint.restore(waiting, transfers: transfers, paired: paired)
        for batch in restored {
            if let idx = batches.firstIndex(where: { $0.id == batch.id }) {
                let existing = Set(batches[idx].recipients.map(\.peerId))
                batches[idx].recipients.append(contentsOf: batch.recipients.filter { !existing.contains($0.peerId) })
            } else {
                batches.append(batch)
            }
        }
        // Only a continuously missing receipt can age out. A known transfer may
        // stay active across several refreshes before membership is available.
        let live = OutgoingReceipts(transfers)
        var missing: [CompanionTextCheckpoint: Date] = [:]
        let previous = missingSince
        waiting.removeAll { entry in
            guard let receipt = live.receipt(entry.transferID, peer: entry.peerID) else {
                let since = previous[entry] ?? now
                if now.timeIntervalSince(since) >= 300 { return true }
                missing[entry] = since
                return false
            }
            if !entry.matches(receipt) { return receipt.isTerminal }
            return paired?.contains(entry.peerID) == true
        }
        missingSince = missing
    }

    mutating func dismiss(_ id: UUID) {
        waiting.removeAll { $0.batchID == id }
        missingSince = missingSince.filter { $0.key.batchID != id }
    }

    mutating func changes(for batches: [SendBatchState]) -> [CompanionTextCheckpoint]? {
        let entries = CompanionTextCheckpoint.capture(batches) + waiting
        guard entries != saved else { return nil }
        saved = entries
        return entries
    }
}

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
        started.recipients.removeAll { $0.transferId == nil || $0.phase.isUnconfirmed }
        return started.recipients.isEmpty ? nil : started
    }

    /// Recipients whose outgoing file offer returned a confirmed native transfer receipt
    /// (excluding failed, declined, cancelled, unconfirmed, and unpaired recipients).
    public var confirmedRecipients: [SendRecipientState] {
        batch.recipients.filter { $0.isPaired && $0.hasConfirmedFileOffer }
    }

    public var confirmedPeerIds: [String] {
        confirmedRecipients.map(\.peerId)
    }

    /// Retains unconfirmed companion text clip IDs on paired recipients:
    /// - When `remainingByPeer` is nil (immediately after file offers complete, before
    ///   companion text sync runs), retains all normalized `itemIDs` on every paired
    ///   recipient (confirmed, failed, and unconfirmed) so nothing is lost if the view
    ///   disappears or companion text sync partially fails.
    /// - When `remainingByPeer` is provided (after companion text sync), retains only
    ///   the missing IDs for confirmed peers (clearing them when empty) while keeping
    ///   companion text blocked on failed and unconfirmed offers.
    public func batchRetainingUnsentText(
        _ itemIDs: [UUID],
        remainingByPeer: [String: [UUID]]? = nil
    ) -> SendBatchState {
        let normalized = SendBatchState.normalizeSourceItemIDs(itemIDs)
        guard !normalized.isEmpty else { return batch }
        var retained = batch
        for index in retained.recipients.indices {
            let recipient = retained.recipients[index]
            guard recipient.isPaired || recipient.phase.isUnconfirmed ||
                    recipient.hasConfirmedFileOffer || recipient.needsSources else {
                retained.recipients[index].pendingTextItemIDs = nil
                continue
            }
            if let remainingByPeer, recipient.isPaired, recipient.hasConfirmedFileOffer {
                retained.recipients[index].pendingTextItemIDs =
                    SendRecipientState.normalizePendingTextItemIDs(remainingByPeer[recipient.peerId])
            } else {
                retained.recipients[index].pendingTextItemIDs = normalized
            }
        }
        return retained
    }

    /// True when zero offers started and zero offers are unconfirmed (every recipient failed).
    public var isAllFailed: Bool {
        startedCount == 0 && unconfirmedCount == 0
    }

    /// Best human-readable failure reason from the failed recipients or summary message.
    public var primaryFailureMessage: String {
        let recipientError = batch.recipients.compactMap { recipient -> String? in
            switch recipient.phase {
            case .failed(let message):
                let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
                return trimmed.isEmpty ? nil : trimmed
            case .declined(let message):
                let trimmed = message?.trimmingCharacters(in: .whitespacesAndNewlines)
                return (trimmed?.isEmpty == false) ? trimmed : "Transfer declined."
            case .cancelled(let message):
                let trimmed = message?.trimmingCharacters(in: .whitespacesAndNewlines)
                return (trimmed?.isEmpty == false) ? trimmed : "Transfer cancelled."
            default:
                return nil
            }
        }.first
        if let recipientError {
            return recipientError
        }
        return feedbackMessage.isEmpty ? "Could not start file transfer." : feedbackMessage
    }

    /// Reconciles this offer result against a fresher native transfer snapshot so a
    /// freshly offered transfer that immediately declined, cancelled, failed, or lost
    /// pairing is never treated as confirmed for companion text delivery.
    public func reconciling(
        with transfers: [NativeFileTransfer],
        pairedPeerIds: Set<String>?
    ) -> SendBatchOfferResult {
        var reconciled = batch
        reconciled.reconcile(with: transfers, pairedPeerIds: pairedPeerIds)
        let reconciledStarted = reconciled.recipients.filter { $0.isPaired && $0.hasConfirmedFileOffer }.count
        let reconciledFailed = reconciled.recipients.filter {
            !$0.requiresTransferCheck && ($0.phase.isRetryableFailure || !$0.isPaired)
        }.map(\.peerId)
        let reconciledUnconfirmed = reconciled.recipients.filter(\.requiresTransferCheck).count
        return SendBatchOfferResult(
            batch: reconciled,
            startedCount: reconciledStarted,
            failedPeerIds: reconciledFailed,
            unconfirmedCount: reconciledUnconfirmed,
            feedbackMessage: SendBatchCoordinator.buildFeedbackMessage(
                startedCount: reconciledStarted,
                failedPeerIds: reconciledFailed,
                unconfirmedCount: reconciledUnconfirmed,
                skippedUnreadableCount: reconciled.skippedUnreadableCount,
                peerNamesById: Dictionary(reconciled.recipients.map { ($0.peerId, $0.peerName) },
                                          uniquingKeysWith: { first, _ in first })
            )
        )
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

    /// Offers a single staged read-only copy of external files to one or more requested peers concurrently,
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
        await offerToRecipients(
            stage: stage,
            requestedPeerIds: requestedPeerIds,
            peers: peers,
            note: note,
            sourceItemIDs: [],
            stageManager: stageManager,
            retainBatchPin: retainBatchPin,
            batchId: batchId,
            createdAt: createdAt,
            sendWithSources: { peerId, paths, offerNote, _ in
                await send(peerId, paths, offerNote)
            }
        )
    }

    /// Offers a single staged read-only copy to one or more requested peers concurrently while
    /// forwarding and persisting `sourceItemIDs` for stored clipboard clip sends so Rust core can
    /// enforce Space and recipient restrictions on both the initial offer and any later retries.
    public static func offerToRecipients(
        stage: StagedSendResult,
        requestedPeerIds: [String],
        peers: [CirclePeer],
        note: String?,
        sourceItemIDs: [UUID],
        stageManager: SendStageManager = .shared,
        retainBatchPin: Bool = true,
        batchId: UUID = UUID(),
        createdAt: Date = Date(),
        sendWithSources: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?, _ sourceItemIDs: [UUID]) async -> String
    ) async -> SendBatchOfferResult {
        // Once staging is complete, run inside an uncancelled Task so every native offer is
        // accounted for and bound to SendStageManager even if the UI view disappears mid-offer.
        await Task {
            let trimmedNote = note?.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedNote = (trimmedNote?.isEmpty == false) ? trimmedNote : nil
            let normalizedSourceIDs = SendBatchState.normalizeSourceItemIDs(sourceItemIDs)
            let pairedById = Dictionary(
                peers.map { ($0.deviceId, $0) },
                uniquingKeysWith: { first, _ in first }
            )
            let orderedIds = SendRecipientSelection.orderedForOffer(requestedPeerIds, peers: peers)

            let partialStoredStage = !normalizedSourceIDs.isEmpty && stage.failedCount > 0
            guard !stage.stagedPaths.isEmpty, !partialStoredStage else {
                stageManager.bindOrDiscard(stageDir: stage.stageDir, peersByTransfer: [:], waitForIdle: false, retainToken: nil)
                let error = partialStoredStage
                    ? "Couldn’t stage every file. Nothing was sent. Check available storage and try again."
                    : SendStageError.noReadableFiles.localizedDescription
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
                    sourceItemIDs: normalizedSourceIDs,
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
                sourceItemIDs: normalizedSourceIDs,
                sendWithSources: sendWithSources
            )

            var peersByTransfer: [String: String] = [:]
            var attemptIDs = Set<String>()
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
                    if recipient.requiresTransferCheck {
                        unconfirmedCount += 1
                    } else if recipient.phase.isRetryableFailure {
                        failedPeerIds.append(peerId)
                    }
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

                case .unconfirmed(let reason, let attemptID):
                    unconfirmedCount += 1
                    if let attemptID {
                        peersByTransfer[attemptID] = peerId
                        attemptIDs.insert(attemptID)
                    }
                    recipients.append(SendRecipientState(
                        peerId: peerId,
                        peerName: peer.name,
                        platform: peer.platform,
                        transferId: attemptID,
                        phase: .unconfirmed(reason),
                        totalFiles: stage.stagedPaths.count,
                        totalBytes: stage.totalBytes,
                        errorMessage: reason
                    ))
                }
            }

            let shouldPinBatch = retainBatchPin && (!peersByTransfer.isEmpty || !retryableFailedIds.isEmpty || unconfirmedCount > 0)
            let retainToken: UUID? = shouldPinBatch ? UUID() : nil
            let waitForIdle = recipients.contains { $0.phase.isUnconfirmed && $0.transferId == nil }

            stageManager.bindOrDiscard(
                stageDir: stage.stageDir,
                peersByTransfer: peersByTransfer,
                waitForIdle: waitForIdle,
                retainToken: retainToken,
                attemptIDs: attemptIDs
            )

            let keepsStage = !peersByTransfer.isEmpty || waitForIdle || retainToken != nil
            let batch = SendBatchState(
                id: batchId,
                createdAt: createdAt,
                stageDir: keepsStage ? stage.stageDir : nil,
                retainToken: retainToken,
                stagedPaths: stage.stagedPaths,
                sourceItemIDs: normalizedSourceIDs,
                fileNames: stage.fileNames,
                fileCount: stage.stagedPaths.count,
                totalBytesPerRecipient: stage.totalBytes,
                note: resolvedNote,
                skippedUnreadableCount: stage.failedCount,
                recipients: recipients
            )

            let startedCount = recipients.filter(\.hasConfirmedFileOffer).count
            let feedback = buildFeedbackMessage(
                startedCount: startedCount,
                failedPeerIds: failedPeerIds,
                unconfirmedCount: unconfirmedCount,
                skippedUnreadableCount: stage.failedCount,
                peerNamesById: pairedById.mapValues(\.name)
            )

            return SendBatchOfferResult(
                batch: batch,
                startedCount: startedCount,
                failedPeerIds: failedPeerIds,
                unconfirmedCount: unconfirmedCount,
                feedbackMessage: feedback
            )
        }.value
    }

    /// Retries a single eligible failed/declined/cancelled recipient in `batch` using the batch's
    /// retained staged files without re-picking or affecting any other recipient.
    /// For stored-clip batches with `sourceItemIDs`, use the `sendWithSources:` overload.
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

    /// Retries a single eligible recipient while forwarding `batch.sourceItemIDs`.
    public static func retryRecipient(
        batch: SendBatchState,
        peerId: String,
        peers: [CirclePeer],
        stageManager: SendStageManager = .shared,
        sendWithSources: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?, _ sourceItemIDs: [UUID]) async -> String
    ) async -> SendBatchState {
        await retryRecipients(
            batch: batch,
            peerIds: [peerId],
            peers: peers,
            stageManager: stageManager,
            sendWithSources: sendWithSources
        )
    }

    /// Retries one or more eligible recipients in an external-file `batch`.
    /// Refuses to offer batches that carry stored-clip `sourceItemIDs` so source restrictions
    /// can never be silently dropped; stored-clip callers must use `sendWithSources:`.
    public static func retryRecipients(
        batch: SendBatchState,
        peerIds: [String],
        peers: [CirclePeer],
        stageManager: SendStageManager = .shared,
        send: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?) async -> String
    ) async -> SendBatchState {
        guard batch.sourceItemIDs.isEmpty else {
            var updated = batch
            let eligible = Set(SendRecipientSelection.orderedForOffer(peerIds, peers: peers).filter { updated.canRetry(peerId: $0) })
            let message = "Stored clip retry requires source clip checks."
            for index in updated.recipients.indices where eligible.contains(updated.recipients[index].peerId) {
                updated.recipients[index].transferId = nil
                updated.recipients[index].phase = .failed(message)
                updated.recipients[index].errorMessage = message
                updated.recipients[index].needsSources = false
            }
            return updated
        }
        return await retryRecipients(
            batch: batch,
            peerIds: peerIds,
            peers: peers,
            stageManager: stageManager,
            sendWithSources: { peerId, paths, note, _ in
                await send(peerId, paths, note)
            }
        )
    }

    /// Retries one or more eligible recipients in `batch` with bounded concurrency (max 3),
    /// forwarding `batch.sourceItemIDs` and acquiring temporary `SendStageManager` pins per offer
    /// so concurrent cleanup sweeps cannot delete the staged files mid-retry.
    /// Unconfirmed and completed recipients are never retried.
    public static func retryRecipients(
        batch: SendBatchState,
        peerIds: [String],
        peers: [CirclePeer],
        stageManager: SendStageManager = .shared,
        sendWithSources: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?, _ sourceItemIDs: [UUID]) async -> String
    ) async -> SendBatchState {
        await Task {
            var updated = batch
            let normalizedSourceIDs = SendBatchState.normalizeSourceItemIDs(updated.sourceItemIDs)
            updated.sourceItemIDs = normalizedSourceIDs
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
                sourceItemIDs: normalizedSourceIDs,
                occupiedIDs: Set(updated.recipients.compactMap { $0.transferId?.lowercased() }),
                sendWithSources: sendWithSources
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
                case .unconfirmed(_, let attemptID):
                    startedId = attemptID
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

                case .unconfirmed(let reason, let attemptID):
                    updated.recipients[idx].transferId = attemptID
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
        sourceItemIDs: [UUID],
        occupiedIDs: Set<String> = [],
        sendWithSources: @escaping @Sendable (_ peerId: String, _ filePaths: [String], _ note: String?, _ sourceItemIDs: [UUID]) async -> String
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
                    let raw = await sendWithSources(peerId, filePaths, note, sourceItemIDs)
                    return (peerId, SendOfferResponse.parse(raw, expectedPeerId: peerId))
                }
            }

            for await (peerId, response) in group {
                results[peerId] = response
                if nextIndex < peerIds.count {
                    let nextPeerId = peerIds[nextIndex]
                    nextIndex += 1
                    group.addTask {
                        let raw = await sendWithSources(nextPeerId, filePaths, note, sourceItemIDs)
                        return (nextPeerId, SendOfferResponse.parse(raw, expectedPeerId: nextPeerId))
                    }
                }
            }
        }
        // A receipt is only usable when it uniquely identifies one recipient.
        let ids = results.compactMapValues { response -> String? in
            switch response {
            case .started(let transfer): return transfer.transfer_id
            case .unconfirmed(_, let attemptID): return attemptID
            case .failed: return nil
            }
        }
        for (id, group) in Dictionary(grouping: ids, by: { $0.value.lowercased() })
            where group.count > 1 || occupiedIDs.contains(id) {
            for (peer, _) in group {
                results[peer] = .unconfirmed("A transfer receipt was reused. Check the other device.")
            }
        }
        return results
    }

    fileprivate static func buildFeedbackMessage(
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
