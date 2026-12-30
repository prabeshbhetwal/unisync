import Foundation
import Combine

typealias ShareRequest = @MainActor (String, [String: Any]) async throws -> [String: Any]

struct ShareTeam: Identifiable, Equatable, Decodable, Sendable {
    struct Member: Identifiable, Equatable, Decodable, Sendable {
        let id, name: String
        let isSelf: Bool
    }
    let id, name: String
    let members: [Member]
    var recipients: [Member] {
        guard members.filter(\.isSelf).count == 1 else { return [] }
        return members.filter { !$0.isSelf }
    }

    @MainActor static func load(using request: ShareRequest = MobileWorkspace.request) async throws -> [Self] {
        struct Directory: Decodable { let teams: [ShareTeam] }
        // teams.state includes the local identity. teams.list omits it.
        let data = try await request("teams.state", [:])
        return try JSONDecoder().decode(Directory.self, from: JSONSerialization.data(withJSONObject: data)).teams
    }
}

struct MultiTeamShareState {
    enum Destination: String, CaseIterable {
        case clipboard = "Clipboard", circle = "Circle", teams = "Teams"
    }
    var destination: Destination = .clipboard
    var clipboardDescription = ""
    var tagText = ""
    var circleNote = ""
    var teamMessage = ""
    /// The space the clips land in for the team. UniSync uses Work when this is not set.
    var teamSpace: String?
    static let appUndoDelays = [5, 10, 15]
    static let extensionUndoSeconds = 1
    var undoSeconds = 5
    var devices: Set<String> = []
    var expanded: Set<String> = []
    private(set) var selected: [String: Set<String>] = [:]
    private(set) var wholeTeams: Set<String> = []

    var tags: [String] {
        var seen = Set<String>()
        return tagText.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    var trimmedDescription: String { clipboardDescription.trimmingCharacters(in: .whitespacesAndNewlines) }
    var trimmedCircleNote: String { circleNote.trimmingCharacters(in: .whitespacesAndNewlines) }

    func circleSharePlan(for clips: [PasteItem], expectedIDs: [UUID]) throws -> CircleSharePlan {
        guard destination == .circle else {
            throw SharedBridgeError(message: "Select Devices to send directly to a device.")
        }
        guard !expectedIDs.isEmpty,
              clips.count == expectedIDs.count,
              Set(expectedIDs).count == expectedIDs.count,
              clips.map(\.id) == expectedIDs else {
            throw SharedBridgeError(message: "A clip is no longer available.")
        }
        guard !clips.contains(where: \.isOtp) else {
            throw SharedBridgeError(message: "Verification codes use the separate code sync settings.")
        }
        let peerIDs = Array(
            Set(devices.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty })
        ).sorted()
        guard !peerIDs.isEmpty else {
            throw SharedBridgeError(message: "Choose at least one recipient device.")
        }
        let note = trimmedCircleNote
        let attachmentClips = clips.filter { $0.type == .file || $0.type == .image }
        let nonAttachmentClips = clips.filter { $0.type != .file && $0.type != .image }

        if attachmentClips.isEmpty && note.isEmpty {
            return .workspaceSync(peerIDs: peerIDs, itemIDs: expectedIDs)
        }
        if !attachmentClips.isEmpty && !nonAttachmentClips.isEmpty && note.isEmpty {
            return .mixed(
                peerIDs: peerIDs,
                transferEntries: attachmentClips.map { .attachment($0.id) },
                syncItemIDs: nonAttachmentClips.map(\.id)
            )
        }
        let entries: [CircleSharePlan.TransferEntry] = clips.enumerated().map { index, clip in
            if clip.type == .file || clip.type == .image {
                return .attachment(clip.id)
            }
            return .textFile(clip.id, fileName: "Clip-\(index + 1).txt")
        }
        return .directFileTransfer(peerIDs: peerIDs, entries: entries, note: note.isEmpty ? nil : note)
    }

    @MainActor static func loadDescription(id: UUID, using request: ShareRequest = MobileWorkspace.request) async throws -> String {
        let data = try await request("share.metadata", ["item_id": id.uuidString])
        return data["description"] as? String ?? ""
    }

    var recipientCount: Int { selected.values.reduce(0) { $0 + $1.count } }
    var selectedTeamIDs: Set<String> { Set(selected.keys) }

    mutating func prune(against teams: [ShareTeam]) {
        expanded.formIntersection(teams.map(\.id))
        for (id, selection) in selected {
            let members = Set(teams.first { $0.id == id }?.recipients.map(\.id) ?? [])
            let retained = selection.intersection(members)
            selected[id] = retained.isEmpty ? nil : retained
            // Never opt newly joined members in without an explicit selection.
            if retained.isEmpty || retained != members { wholeTeams.remove(id) }
        }
    }

    mutating func toggleWhole(_ team: ShareTeam) {
        let ids = Set(team.recipients.map(\.id))
        guard !ids.isEmpty else { return }
        if wholeTeams.remove(team.id) != nil {
            selected[team.id] = nil
        } else {
            wholeTeams.insert(team.id)
            selected[team.id] = ids
        }
    }

    mutating func toggle(_ member: String, in team: ShareTeam) {
        guard team.recipients.contains(where: { $0.id == member }) else { return }
        wholeTeams.remove(team.id)
        var ids = selected[team.id] ?? []
        if !ids.insert(member).inserted { ids.remove(member) }
        selected[team.id] = ids.isEmpty ? nil : ids
    }

    func metadataArguments(id: UUID, ticket: UUID) -> [String: Any] {
        let body = trimmedDescription
        return ["item_id": id.uuidString, "ticket": ticket.uuidString, "description": body.isEmpty ? NSNull() : body as Any]
    }

    @MainActor func saveDescription(id: UUID, ticket: UUID, using request: ShareRequest = MobileWorkspace.request) async throws {
        let response = try await request("share.setMetadata", metadataArguments(id: id, ticket: ticket))
        guard response["updated"] as? Bool == true else {
            throw SharedBridgeError(message: "The description wasn’t updated.")
        }
    }

    func dispatchArguments(teams: [ShareTeam], ids: [String], versions: [String: String]) throws -> [String: Any] {
        guard destination == .teams, recipientCount > 0, !ids.isEmpty,
              Set(ids).count == ids.count, Set(ids) == Set(versions.keys),
              versions.values.allSatisfy({ !$0.isEmpty }),
              Self.appUndoDelays.contains(undoSeconds) || undoSeconds == Self.extensionUndoSeconds else {
            throw SharedBridgeError(message: "Review your clips and recipients again.")
        }
        let targets = try selected.keys.sorted().map { key -> [String: Any] in
            guard let team = teams.first(where: { $0.id == key }), let ids = selected[key] else {
                throw SharedBridgeError(message: "Team unavailable. Refresh your teams.")
            }
            let members = Set(team.recipients.map(\.id))
            guard ids.isSubset(of: members), !wholeTeams.contains(key) || members == ids else {
                throw SharedBridgeError(message: "Team membership changed. Review recipients again.")
            }
            if wholeTeams.contains(key) { return ["team_id": key, "all_members": true] }
            return ["team_id": key, "recipient_user_ids": ids.sorted()]
        }
        var args: [String: Any] = [
            "team_targets": targets, "item_ids": ids, "review_versions": versions,
            "undo_delay_secs": undoSeconds, "shield_policy": "strict"
        ]
        let message = teamMessage.trimmingCharacters(in: .whitespacesAndNewlines)
        if !message.isEmpty { args["message"] = message }
        if let teamSpace { args["target_space"] = teamSpace }
        return args
    }
}

enum CircleSharePlan: Equatable, Sendable {
    enum TransferEntry: Equatable, Sendable {
        case attachment(UUID)
        case textFile(UUID, fileName: String)

        var itemID: UUID {
            switch self {
            case let .attachment(id), let .textFile(id, _):
                return id
            }
        }
    }

    case workspaceSync(peerIDs: [String], itemIDs: [UUID])
    case directFileTransfer(peerIDs: [String], entries: [TransferEntry], note: String?)
    case mixed(peerIDs: [String], transferEntries: [TransferEntry], syncItemIDs: [UUID])

    var peerIDs: [String] {
        switch self {
        case let .workspaceSync(peerIDs, _),
             let .directFileTransfer(peerIDs, _, _),
             let .mixed(peerIDs, _, _):
            return peerIDs
        }
    }

    var transferEntries: [TransferEntry] {
        switch self {
        case .workspaceSync:
            return []
        case let .directFileTransfer(_, entries, _),
             let .mixed(_, entries, _):
            return entries
        }
    }

    var transferSourceItemIDs: [UUID] {
        var seen = Set<UUID>()
        return transferEntries.map(\.itemID).filter { seen.insert($0).inserted }
    }

    var syncItemIDs: [UUID] {
        switch self {
        case let .workspaceSync(_, itemIDs),
             let .mixed(_, _, itemIDs):
            return itemIDs
        case .directFileTransfer:
            return []
        }
    }

    var note: String? {
        switch self {
        case let .directFileTransfer(_, _, note):
            return note
        case .workspaceSync, .mixed:
            return nil
        }
    }

    var allItemIDs: [UUID] {
        var seen = Set<UUID>()
        return (transferSourceItemIDs + syncItemIDs).filter { seen.insert($0).inserted }
    }
}

struct CircleShareResult: Equatable, Sendable {
    let message: String
    let fullyConfirmed: Bool
    let pendingTextByPeer: [String: [UUID]]

    init(
        message: String,
        fullyConfirmed: Bool,
        pendingTextByPeer: [String: [UUID]] = [:]
    ) {
        self.message = message
        self.fullyConfirmed = fullyConfirmed
        self.pendingTextByPeer = pendingTextByPeer
    }
}

@MainActor
enum CircleShareExecutor {
    static func execute(
        plan: CircleSharePlan,
        clips: [PasteItem],
        requireVisible: @MainActor (UUID) async throws -> Void,
        prepareAttachments: @MainActor (PasteItem) async throws -> [URL],
        textRepresentations: @MainActor (PasteItem) async throws -> NativeItemText,
        offerFiles: @MainActor (_ peerIDs: [String], _ urls: [URL], _ note: String?, _ sourceItemIDs: [UUID], _ onOffersStarting: (@MainActor () -> Void)?) async throws -> SendBatchOfferResult,
        syncClip: @MainActor (_ peerID: String, _ itemID: UUID) async throws -> Bool,
        syncCompanion: (@MainActor (_ peerID: String, _ itemID: UUID, _ transferID: String) async throws -> Bool)? = nil,
        onPendingTextUpdate: (@MainActor (_ batchID: UUID, _ peerID: String, _ transferID: String, _ remainingItemIDs: [UUID]) -> Void)? = nil,
        onPendingTextSyncingChange: (@MainActor (_ batchID: UUID, _ peerID: String, _ active: Bool) -> Void)? = nil,
        onPhaseChange: (@MainActor (String) -> Void)? = nil,
        onOffersStarting: (@MainActor () -> Void)? = nil,
        temporaryRoot: URL = URL.temporaryDirectory
    ) async throws -> CircleShareResult {
        try Task.checkCancellation()
        let clipsByID = Dictionary(clips.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })

        onPhaseChange?("Checking clips…")
        for id in plan.allItemIDs {
            try Task.checkCancellation()
            try await requireVisible(id)
            try Task.checkCancellation()
        }

        let transferEntries = plan.transferEntries
        let needsTempDirectory = transferEntries.contains {
            if case .textFile = $0 { return true }
            return false
        }
        let tempDir: URL?
        if needsTempDirectory {
            let dir = temporaryRoot.appending(path: "unisync-share-\(UUID().uuidString)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            tempDir = dir
        } else {
            tempDir = nil
        }
        defer {
            if let tempDir {
                try? FileManager.default.removeItem(at: tempDir)
            }
        }

        var urls: [URL] = []
        if !transferEntries.isEmpty {
            onPhaseChange?("Preparing files…")
            for entry in transferEntries {
                try Task.checkCancellation()
                switch entry {
                case let .attachment(id):
                    guard let clip = clipsByID[id] else {
                        throw SharedBridgeError(message: "A clip is no longer available.")
                    }
                    let prepared = try await prepareAttachments(clip)
                    try Task.checkCancellation()
                    guard !prepared.isEmpty else {
                        throw SharedBridgeError(message: "Couldn’t prepare every attachment. Nothing was sent.")
                    }
                    urls += prepared
                case let .textFile(id, fileName):
                    guard let clip = clipsByID[id], let tempDir else {
                        throw SharedBridgeError(message: "A clip is no longer available.")
                    }
                    let content = try await textRepresentations(clip)
                    try Task.checkCancellation()
                    urls.append(try content.writeShareFile(to: tempDir.appending(path: fileName)))
                }
            }

            // Re-verify Space visibility and cancellation after potentially slow materialization.
            for id in plan.allItemIDs {
                try Task.checkCancellation()
                try await requireVisible(id)
                try Task.checkCancellation()
            }
        }

        switch plan {
        case let .workspaceSync(peerIDs, itemIDs):
            try Task.checkCancellation()
            onOffersStarting?()
            onPhaseChange?("Syncing to devices…")
            let outcome = try await runWorkspaceSync(peerIDs: peerIDs, itemIDs: itemIDs, syncClip: syncClip)
            guard outcome.acknowledged > 0 else {
                throw SharedBridgeError(
                    message: outcome.firstError ?? "No device confirmed the sync request. Check that it’s online and try again."
                )
            }
            let fullyConfirmed = outcome.acknowledged == outcome.total && outcome.failed == 0
            let message: String
            if fullyConfirmed {
                message = outcome.total == 1
                    ? "Synced to device."
                    : "\(outcome.acknowledged) of \(outcome.total) sync requests confirmed."
            } else {
                message = "\(outcome.acknowledged) of \(outcome.total) sync requests confirmed."
            }
            return CircleShareResult(message: message, fullyConfirmed: fullyConfirmed)

        case let .directFileTransfer(peerIDs, _, note):
            try Task.checkCancellation()
            onPhaseChange?("Starting transfer…")
            let offer = try await offerFiles(peerIDs, urls, note, plan.transferSourceItemIDs, onOffersStarting)
            return try evaluateOfferResult(offer, totalPeers: peerIDs.count)

        case let .mixed(peerIDs, _, syncItemIDs):
            try Task.checkCancellation()
            onPhaseChange?("Starting transfer…")
            let normalizedSyncIDs = SendBatchState.normalizeSourceItemIDs(syncItemIDs)
            let offer = try await offerFiles(peerIDs, urls, nil, plan.transferSourceItemIDs, onOffersStarting)
            let transferOutcome = try evaluateOfferResult(offer, totalPeers: peerIDs.count)
            // Companion text is only attempted for peers with a safely confirmed file offer
            // (never failed or unconfirmed offers). Any remaining unconfirmed text IDs are
            // tracked per peer so Transfers can retry only the missing text without resending files.
            let confirmedTargets: [(peerID: String, transferID: String)] = offer.confirmedRecipients.compactMap { recipient in
                guard let transferID = recipient.transferId else { return nil }
                return (recipient.peerId, transferID)
            }
            let confirmedTransferByPeer = Dictionary(
                confirmedTargets.map { ($0.peerID, $0.transferID) },
                uniquingKeysWith: { first, _ in first }
            )
            var activeSyncPeers = Set(confirmedTargets.map(\.peerID))
            for target in confirmedTargets {
                onPendingTextSyncingChange?(offer.batch.id, target.peerID, true)
            }
            defer {
                for target in confirmedTargets where activeSyncPeers.remove(target.peerID) != nil {
                    onPendingTextSyncingChange?(offer.batch.id, target.peerID, false)
                }
            }

            let total = peerIDs.count * normalizedSyncIDs.count
            var confirmed = 0
            var remainingByPeer: [String: [UUID]] = [:]
            for recipient in offer.batch.recipients where recipient.isPaired {
                let peer = recipient.peerId
                guard let transferID = confirmedTransferByPeer[peer] else {
                    if !normalizedSyncIDs.isEmpty {
                        remainingByPeer[peer] = normalizedSyncIDs
                    }
                    continue
                }
                let remaining = await sendPendingText(
                    peerID: peer,
                    itemIDs: normalizedSyncIDs,
                    syncClip: { peerID, itemID in
                        if let syncCompanion {
                            return try await syncCompanion(peerID, itemID, transferID)
                        }
                        return try await syncClip(peerID, itemID)
                    },
                    onProgress: { currentRemaining in
                        onPendingTextUpdate?(offer.batch.id, peer, transferID, currentRemaining)
                    }
                )
                onPendingTextUpdate?(offer.batch.id, peer, transferID, remaining)
                if activeSyncPeers.remove(peer) != nil {
                    onPendingTextSyncingChange?(offer.batch.id, peer, false)
                }
                confirmed += normalizedSyncIDs.count - remaining.count
                if !remaining.isEmpty {
                    remainingByPeer[peer] = remaining
                }
            }
            let textWord = total == 1 ? "text clip" : "text clips"
            let syncMessage = confirmed == total
                ? "Synced \(confirmed) of \(total) \(textWord)."
                : "Confirmed \(confirmed) of \(total) \(textWord)."
            let fullyConfirmed = transferOutcome.fullyConfirmed && confirmed == total && remainingByPeer.isEmpty
            return CircleShareResult(
                message: "\(transferOutcome.message) \(syncMessage)",
                fullyConfirmed: fullyConfirmed,
                pendingTextByPeer: remainingByPeer
            )
        }
    }

    static func evaluateOfferResult(_ offer: SendBatchOfferResult, totalPeers: Int) throws -> CircleShareResult {
        guard !offer.isAllFailed else {
            throw SharedBridgeError(message: offer.primaryFailureMessage)
        }
        if offer.startedCount == 0 && offer.unconfirmedCount > 0 {
            return CircleShareResult(
                message: "Transfer status couldn’t be confirmed. Check Transfers before retrying.",
                fullyConfirmed: false
            )
        }
        if offer.startedCount > 0 && offer.failedPeerIds.isEmpty && offer.unconfirmedCount == 0 {
            let summary = offer.startedCount == 1
                ? "Transfer started · Check Transfers for progress."
                : "Started sending to \(offer.startedCount) devices · Check Transfers for progress."
            return CircleShareResult(message: summary, fullyConfirmed: true)
        }
        let detail = offer.feedbackMessage.isEmpty
            ? "Started sending to \(offer.startedCount) of \(totalPeers) devices"
            : offer.feedbackMessage
        return CircleShareResult(
            message: "\(detail) · Check Transfers for progress.",
            fullyConfirmed: false
        )
    }

    private static func runWorkspaceSync(
        peerIDs: [String],
        itemIDs: [UUID],
        syncClip: @MainActor (_ peerID: String, _ itemID: UUID) async throws -> Bool
    ) async throws -> (acknowledged: Int, failed: Int, total: Int, firstError: String?) {
        var acknowledged = 0
        var failed = 0
        var firstError: String?
        for peer in peerIDs {
            for id in itemIDs {
                try Task.checkCancellation()
                do {
                    if try await syncClip(peer, id) {
                        acknowledged += 1
                    }
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    failed += 1
                    if firstError == nil { firstError = error.localizedDescription }
                }
            }
        }
        return (acknowledged, failed, peerIDs.count * itemIDs.count, firstError)
    }

    static func sendPendingText(
        peerID: String,
        itemIDs: [UUID],
        syncClip: @MainActor (_ peerID: String, _ itemID: UUID) async throws -> Bool,
        onProgress: (@MainActor (_ remaining: [UUID]) -> Void)? = nil
    ) async -> [UUID] {
        let normalized = SendBatchState.normalizeSourceItemIDs(itemIDs)
        guard !normalized.isEmpty else {
            onProgress?([])
            return []
        }
        var remaining = normalized
        for id in normalized {
            if (try? await syncClip(peerID, id)) == true {
                remaining.removeAll { $0 == id }
                onProgress?(remaining)
            }
        }
        return remaining
    }

    /// Retries ONLY missing companion text for recipients whose file offers are already
    /// safely confirmed (`.offered`, `.transferring`, or `.completed`) and still paired.
    /// Never re-offers files and never requires retained staged files on disk.
    static func retryMissingCompanionText(
        batch: SendBatchState,
        peerIDs: [String],
        latestTransfers: [NativeFileTransfer],
        pairedPeerIDs: Set<String>,
        syncClip: @MainActor (_ peerID: String, _ itemID: UUID) async throws -> Bool,
        onProgress: (@MainActor (_ peerID: String, _ transferID: String, _ remaining: [UUID]) -> Void)? = nil
    ) async -> (batch: SendBatchState, attemptedCount: Int, confirmedCount: Int, missingCount: Int) {
        var verified = batch
        verified.reconcile(with: latestTransfers, pairedPeerIds: pairedPeerIDs)
        let targets = verified.confirmedTextRetryTargets(for: peerIDs)
        var attemptedCount = 0
        var confirmedCount = 0
        var missingCount = 0
        for target in targets {
            attemptedCount += target.itemIDs.count
            let remaining = await sendPendingText(
                peerID: target.peerId,
                itemIDs: target.itemIDs,
                syncClip: syncClip,
                onProgress: { current in
                    onProgress?(target.peerId, target.transferId, current)
                }
            )
            verified.setPendingTextItemIDs(remaining, forPeer: target.peerId, expectedTransferId: target.transferId)
            onProgress?(target.peerId, target.transferId, remaining)
            confirmedCount += target.itemIDs.count - remaining.count
            missingCount += remaining.count
        }
        return (verified, attemptedCount, confirmedCount, missingCount)
    }
}

extension NativeItemText {
    /// Preserve the original representation chosen by the native export check.
    /// Converting rich text to display text would change the payload.
    func writeShareFile(to target: URL) throws -> URL {
        let url: URL
        let bytes: Data
        if let text {
            url = target
            bytes = Data(text.utf8)
        } else if let html {
            url = target.deletingPathExtension().appendingPathExtension("html")
            bytes = Data(html.utf8)
        } else if let rtf = rtf_b64 {
            url = target.deletingPathExtension().appendingPathExtension("rtf")
            bytes = rtf
        } else {
            throw SharedBridgeError(message: "The complete text is unavailable.")
        }
        try bytes.write(to: url, options: .atomic)
        return url
    }
}

enum MultiTeamSubmission: Equatable {
    case pending(String), submitting(String), cancelled, complete([Result])
    struct Result: Equatable, Decodable {
        let team_id: String
        let submitted: Bool
        private let rawError: String?
        private enum CodingKeys: String, CodingKey { case team_id, submitted, rawError = "error" }
        var error: String? {
            let message = rawError?.trimmingCharacters(in: .whitespacesAndNewlines)
            return message?.isEmpty == true ? nil : message
        }
    }

    init(_ data: [String: Any], expectedTeams: Set<String>, undoID: String? = nil) throws {
        let invalid = SharedBridgeError(message: "Send status unknown. Check team history before trying again.")
        if data["state"] as? String == "complete" {
            guard let rows = data["results"] as? [[String: Any]] else { throw invalid }
            let results = try JSONDecoder().decode([Result].self, from: JSONSerialization.data(withJSONObject: rows))
            guard !results.isEmpty, results.count == expectedTeams.count,
                  Set(results.map(\.team_id)) == expectedTeams else { throw invalid }
            self = .complete(results)
            return
        }
        if data["state"] as? String == "cancelled" {
            if let id = data["undo_id"] as? String, !id.isEmpty, let undoID, id != undoID { throw invalid }
            self = .cancelled
            return
        }
        guard let id = data["undo_id"] as? String, !id.isEmpty, undoID == nil || id == undoID else { throw invalid }
        switch data["state"] as? String {
        case "pending": self = .pending(id)
        case "submitting": self = .submitting(id)
        default: throw invalid
        }
    }
}

@MainActor
final class MultiTeamDelivery: ObservableObject {
    @Published private(set) var undoAvailable = false
    @Published private(set) var progress = ""
    private var cancelRequested = false
    private var sending = false
    private var pollSleep: Task<Void, Error>?
    private let request: ShareRequest

    init(request: @escaping ShareRequest = MobileWorkspace.request) {
        self.request = request
    }

    func undo() {
        guard sending else { return }
        guard !cancelRequested else { return }
        cancelRequested = true
        guard undoAvailable else { return }
        pollSleep?.cancel()
        undoAvailable = false
        progress = "Requesting cancellation…"
    }

    func review(_ ids: [String]) async throws -> [String: String] {
        let data = try await request("dispatch.clips", ["ids": ids])
        var versions = [String: String]()
        for row in data["clips"] as? [[String: Any]] ?? [] {
            guard let id = row["id"] as? String, let version = row["review_version"] as? String,
                  !version.isEmpty, row["is_otp"] as? Bool == false else { continue }
            guard row["blob_cached"] as? Bool == true, row["availability"] as? String == "local_cached" else {
                throw SharedBridgeError(message: "Download the attachment to this device, then refresh teams.")
            }
            versions[id] = version
        }
        guard !ids.isEmpty, Set(ids) == Set(versions.keys) else {
            throw SharedBridgeError(message: "A clip is protected or unavailable. Review your selection.")
        }
        return versions
    }

    func send(_ draft: MultiTeamShareState, ids: [String], versions: [String: String],
              engineDeadline: ContinuousClock.Instant? = nil) async throws -> String {
        guard !sending else { throw SharedBridgeError(message: "A team send is already in progress.") }
        sending = true
        cancelRequested = false
        progress = "Checking recipients…"
        defer { sending = false; undoAvailable = false; progress = "" }
        func requireSendBudget() throws {
            try Task.checkCancellation()
            if let engineDeadline, ContinuousClock.now + .seconds(draft.undoSeconds) + .milliseconds(200) >= engineDeadline {
                throw SharedBridgeError(message: "Not enough time to send. Open UniSync to share the saved clips.")
            }
        }
        try requireSendBudget()
        let teams = try await ShareTeam.load(using: request)
        guard !cancelRequested, !Task.isCancelled else { return "Team send cancelled." }
        try requireSendBudget()
        let args = try draft.dispatchArguments(teams: teams, ids: ids, versions: versions)
        let result = try await request("dispatch.sendMultiTeam", args)
        var submission = try MultiTeamSubmission(result, expectedTeams: draft.selectedTeamIDs)
        let undoDeadline = ContinuousClock.now + .seconds(draft.undoSeconds)
        let deadline = engineDeadline ?? undoDeadline + .seconds(30)
        let interval: Duration = engineDeadline == nil ? .milliseconds(300) : .milliseconds(80)
        var attemptedUndo = false
        while true {
            switch submission {
            case .cancelled:
                return "Team send cancelled."
            case .complete(let results):
                return results.map { row in
                    let name = teams.first { $0.id == row.team_id }?.name ?? "Team"
                    return row.submitted && row.error == nil
                        ? "\(name) · Submitted"
                        : "\(name) · \(row.error ?? "Not submitted")"
                }.joined(separator: "\n")
            case .pending(let id), .submitting(let id):
                let pending = submission == .pending(id)
                undoAvailable = pending && !attemptedUndo && !cancelRequested
                let remaining = max(0, ContinuousClock.now.duration(to: undoDeadline).components.seconds + 1)
                progress = undoAvailable && remaining > 0 ? "Sending in \(remaining)s…" : "Checking send status…"
                do {
                    if !(pending && cancelRequested && !attemptedUndo) {
                        let wake = min(deadline, .now + interval)
                        let sleep = Task { try await Task.sleep(until: wake, clock: .continuous) }
                        pollSleep = sleep
                        defer { pollSleep = nil }
                        try await withTaskCancellationHandler {
                            try await sleep.value
                        } onCancel: {
                            sleep.cancel()
                        }
                    }
                    try Task.checkCancellation()
                    if ContinuousClock.now >= deadline || (pending && cancelRequested && !attemptedUndo) {
                        throw CancellationError()
                    }
                    let reply = try await request("dispatch.multiTeamResult", ["undo_id": id])
                    submission = try MultiTeamSubmission(reply, expectedTeams: draft.selectedTeamIDs, undoID: id)
                } catch {
                    // Backgrounding can also coincide with a failed status read.
                    guard error is CancellationError || Task.isCancelled || cancelRequested else {
                        // One failed read says nothing about the send. Keep Undo and ask again; the
                        // deadline above ends the wait.
                        continue
                    }
                    guard pending, !attemptedUndo else {
                        throw SharedBridgeError(message: "Send status unknown. Check team history before trying again.")
                    }
                    attemptedUndo = true
                    undoAvailable = false
                    // MobileWorkspace rejects cancelled callers. Await an independent cleanup
                    // task before the extension stops the engine and releases instance.lock.
                    submission = try await Task { @MainActor [request] in
                        let reply = try await request("dispatch.undoMultiTeam", ["undo_id": id])
                        return try MultiTeamSubmission(reply, expectedTeams: draft.selectedTeamIDs, undoID: id)
                    }.value
                }
            }
        }
    }
}
