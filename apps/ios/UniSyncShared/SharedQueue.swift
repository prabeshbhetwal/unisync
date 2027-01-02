import Foundation
#if canImport(UniformTypeIdentifiers)
import UniformTypeIdentifiers
#endif

#if canImport(Darwin)
import Darwin
#endif

public enum SharedDestination: String, Codable, CaseIterable, Identifiable, Sendable {
    case clipboard
    case directTransfer

    public var id: String { rawValue }
}

public enum SharedQueueEntryStatus: String, Codable, Sendable {
    case queued
    case importing
    case failed
}

public enum SharedAttachmentKind: String, Codable, Sendable {
    case text
    case url
    case image
    case video
    case file

    public var title: String {
        switch self {
        case .text: return "Text"
        case .url: return "Link"
        case .image: return "Image"
        case .video: return "Video"
        case .file: return "File"
        }
    }

    public var symbol: String {
        switch self {
        case .text: return "text.alignleft"
        case .url: return "globe"
        case .image: return "photo"
        case .video: return "video"
        case .file: return "doc"
        }
    }
}

public struct SharedAttachmentItem: Codable, Identifiable, Equatable, Sendable {
    public var id: UUID
    public var kind: SharedAttachmentKind
    public var text: String?
    public var html: String?
    public var rtfBase64: String?
    public var relativePath: String?
    public var thumbnailRelativePath: String?
    public var fileName: String?
    public var mimeType: String?
    public var byteSize: Int64
    public var advertisedFormats: [String]

    public init(
        id: UUID = UUID(),
        kind: SharedAttachmentKind,
        text: String? = nil,
        html: String? = nil,
        rtfBase64: String? = nil,
        relativePath: String? = nil,
        thumbnailRelativePath: String? = nil,
        fileName: String? = nil,
        mimeType: String? = nil,
        byteSize: Int64 = 0,
        advertisedFormats: [String] = []
    ) {
        self.id = id
        self.kind = kind
        self.text = text
        self.html = html
        self.rtfBase64 = rtfBase64
        self.relativePath = relativePath
        self.thumbnailRelativePath = thumbnailRelativePath
        self.fileName = fileName
        self.mimeType = mimeType
        self.byteSize = byteSize
        self.advertisedFormats = advertisedFormats
    }

    public var displayTitle: String {
        if let fileName, !fileName.isEmpty { return fileName }
        if let text, !text.isEmpty {
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        return kind.title
    }
}

public struct SharedTransferRecipient: Codable, Identifiable, Equatable, Hashable, Sendable {
    public var deviceId: String
    public var name: String

    public var id: String { deviceId }

    public init(deviceId: String, name: String) {
        self.deviceId = deviceId
        self.name = name
    }
}

public struct SharedQueueEntry: Codable, Identifiable, Equatable, Sendable {
    public var id: UUID
    public var createdAt: Date
    public var destination: SharedDestination
    public var targetPeerId: String?
    public var targetPeerName: String?
    public var targetRecipients: [SharedTransferRecipient]
    public var requiresSendConfirmation: Bool
    /// Written before entering Rust. After interruption no offer with an unknown outcome is replayed.
    public fileprivate(set) var unconfirmedPeerIds: Set<String>
    public var note: String?
    public var clipboardDescription: String?
    public var tags: [String]
    public var items: [SharedAttachmentItem]
    public var status: SharedQueueEntryStatus
    public var attempts: Int
    public var lastAttemptAt: Date?
    public var errorMessage: String?

    enum CodingKeys: String, CodingKey {
        case id
        case createdAt
        case destination
        case targetPeerId
        case targetPeerName
        case targetRecipients
        case requiresSendConfirmation
        case unconfirmedPeerIds
        case note
        case clipboardDescription
        case tags
        case items
        case status
        case attempts
        case lastAttemptAt
        case errorMessage
    }

    public init(
        id: UUID = UUID(),
        createdAt: Date = Date(),
        destination: SharedDestination = .clipboard,
        targetPeerId: String? = nil,
        targetPeerName: String? = nil,
        targetRecipients: [SharedTransferRecipient] = [],
        requiresSendConfirmation: Bool = false,
        note: String? = nil,
        clipboardDescription: String? = nil,
        tags: [String] = [],
        items: [SharedAttachmentItem],
        status: SharedQueueEntryStatus = .queued,
        attempts: Int = 0,
        lastAttemptAt: Date? = nil,
        errorMessage: String? = nil
    ) {
        self.id = id
        self.createdAt = createdAt
        self.destination = destination
        self.requiresSendConfirmation = requiresSendConfirmation
        self.unconfirmedPeerIds = []
        let normalized = Self.normalizeRecipients(
            explicit: targetRecipients,
            legacyPeerId: targetPeerId,
            legacyPeerName: targetPeerName
        )
        self.targetRecipients = normalized
        self.targetPeerId = normalized.first?.deviceId
        if !normalized.isEmpty {
            self.targetPeerName = SendRecipientSelection.formatRecipientSummary(names: normalized.map(\.name))
        } else {
            self.targetPeerName = targetPeerName
        }
        self.note = destination == .directTransfer ? note : nil
        self.clipboardDescription = destination == .clipboard ? clipboardDescription : nil
        self.tags = tags
        self.items = items
        self.status = status
        self.attempts = attempts
        self.lastAttemptAt = lastAttemptAt
        self.errorMessage = errorMessage
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try container.decode(UUID.self, forKey: .id)
        self.createdAt = try container.decode(Date.self, forKey: .createdAt)
        let decodedDestination = try container.decode(SharedDestination.self, forKey: .destination)
        self.destination = decodedDestination
        let decodedPeerId = try container.decodeIfPresent(String.self, forKey: .targetPeerId)
        let decodedPeerName = try container.decodeIfPresent(String.self, forKey: .targetPeerName)
        let decodedRecipients = try container.decodeIfPresent([SharedTransferRecipient].self, forKey: .targetRecipients) ?? []
        let normalized = Self.normalizeRecipients(
            explicit: decodedRecipients,
            legacyPeerId: decodedPeerId,
            legacyPeerName: decodedPeerName
        )
        self.targetRecipients = normalized
        self.targetPeerId = normalized.first?.deviceId
        if !normalized.isEmpty {
            self.targetPeerName = SendRecipientSelection.formatRecipientSummary(names: normalized.map(\.name))
        } else {
            self.targetPeerName = decodedPeerName
        }
        self.note = decodedDestination == .directTransfer ? try container.decodeIfPresent(String.self, forKey: .note) : nil
        self.clipboardDescription = decodedDestination == .clipboard
            ? try container.decodeIfPresent(String.self, forKey: .clipboardDescription) : nil
        self.tags = try container.decodeIfPresent([String].self, forKey: .tags) ?? []
        self.items = try container.decode([SharedAttachmentItem].self, forKey: .items)
        let decodedStatus = try container.decode(SharedQueueEntryStatus.self, forKey: .status)
        let decodedAttempts = try container.decodeIfPresent(Int.self, forKey: .attempts) ?? 0
        self.status = decodedStatus
        self.attempts = decodedAttempts
        // A legacy extension could offer directly from the queue and then put the
        // manifest back in queued status. Require review instead of repeating that send.
        let held = try container.decodeIfPresent(Set<String>.self, forKey: .unconfirmedPeerIds)
        let legacy = decodedDestination == .directTransfer && held == nil
        let legacyAttempt = legacy && (decodedAttempts > 0 || decodedStatus != .queued)
        self.requiresSendConfirmation = try container.decodeIfPresent(Bool.self, forKey: .requiresSendConfirmation) ?? legacy
        self.unconfirmedPeerIds = held ?? (legacyAttempt ? Set(normalized.map(\.deviceId)) : [])
        self.lastAttemptAt = try container.decodeIfPresent(Date.self, forKey: .lastAttemptAt)
        if legacyAttempt && decodedStatus == .queued {
            self.status = .failed
            self.errorMessage = "Check active transfers before discarding this earlier share."
        } else {
            self.errorMessage = try container.decodeIfPresent(String.self, forKey: .errorMessage)
        }
    }

    public var resolvedTargetRecipients: [SharedTransferRecipient] {
        Self.normalizeRecipients(
            explicit: targetRecipients,
            legacyPeerId: targetPeerId,
            legacyPeerName: targetPeerName
        )
    }

    public var resolvedTargetPeerIds: [String] {
        resolvedTargetRecipients.map(\.deviceId)
    }

    public var pendingRecipients: [SharedTransferRecipient] {
        resolvedTargetRecipients.filter { !unconfirmedPeerIds.contains($0.deviceId) }
    }

    fileprivate mutating func removeStartedPeer(_ peerId: String) {
        targetRecipients.removeAll { $0.deviceId == peerId }
        targetPeerId = targetRecipients.first?.deviceId
        targetPeerName = recipientSummaryLabel
    }

    public var recipientSummaryLabel: String? {
        let recipients = resolvedTargetRecipients
        guard !recipients.isEmpty else { return nil }
        return SendRecipientSelection.formatRecipientSummary(names: recipients.map(\.name))
    }

    public var totalBytes: Int64 {
        items.reduce(0) { $0 + max(0, $1.byteSize) }
    }

    public var summaryLabel: String {
        if items.count == 1, let first = items.first {
            return first.displayTitle
        }
        return "\(items.count) shared items"
    }

    private static func normalizeRecipients(
        explicit: [SharedTransferRecipient],
        legacyPeerId: String?,
        legacyPeerName: String?
    ) -> [SharedTransferRecipient] {
        var result: [SharedTransferRecipient] = []
        var seen: Set<String> = []
        for recipient in explicit {
            let trimmedId = recipient.deviceId.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedId.isEmpty, seen.insert(trimmedId).inserted else { continue }
            let trimmedName = recipient.name.trimmingCharacters(in: .whitespacesAndNewlines)
            result.append(SharedTransferRecipient(
                deviceId: trimmedId,
                name: trimmedName.isEmpty ? trimmedId : trimmedName
            ))
        }
        if !result.isEmpty {
            return result
        }
        if let legacyPeerId {
            let trimmedId = legacyPeerId.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedId.isEmpty {
                let trimmedName = legacyPeerName?.trimmingCharacters(in: .whitespacesAndNewlines)
                let resolvedName = (trimmedName?.isEmpty == false) ? trimmedName! : trimmedId
                return [SharedTransferRecipient(deviceId: trimmedId, name: resolvedName)]
            }
        }
        return []
    }
}

public struct SharedPeerSummary: Codable, Identifiable, Equatable, Sendable {
    public var deviceId: String
    public var name: String
    public var platform: String
    public var online: Bool
    public var transportTitle: String

    public var id: String { deviceId }

    public init(deviceId: String, name: String, platform: String, online: Bool, transportTitle: String) {
        self.deviceId = deviceId
        self.name = name
        self.platform = platform
        self.online = online
        self.transportTitle = transportTitle
    }
}

public struct SharedRuntimeSnapshot: Codable, Equatable, Sendable {
    public var updatedAt: Date
    public var hasCircle: Bool
    public var circleEpoch: Int?
    public var peers: [SharedPeerSummary]
    public var mainAppActive: Bool

    public init(
        updatedAt: Date = Date(),
        hasCircle: Bool,
        circleEpoch: Int?,
        peers: [SharedPeerSummary],
        mainAppActive: Bool
    ) {
        self.updatedAt = updatedAt
        self.hasCircle = hasCircle
        self.circleEpoch = circleEpoch
        self.peers = peers
        self.mainAppActive = mainAppActive
    }
}

/// Persistent, crash-safe, cross-process queue inside the shared App Group container.
///
/// The Share Extension stages real attachments into per-entry UUID folders and writes an atomic
/// `manifest.json` under a POSIX `flock` + `NSFileCoordinator` critical section. The queue itself never
/// touches the profile. The extension opens the shared profile separately, only while it holds
/// `DataDirOwnerLock` and only after the main app has created it.
public enum SharedImportQueue {
    /// The host holds the active profile lock for this drain, including the OTP handoff.
    static func beginDrain(
        into profile: ProfileResolution,
        sharedProfile: URL? = UniSyncSharedContainer.sharedProfileDirectoryURL(),
        overrideRoot: URL? = nil
    ) -> [SharedQueueEntry]? {
        guard canDrain(into: profile, sharedProfile: sharedProfile) else { return nil }
        recoverInterruptedImports(overrideRoot: overrideRoot)
        return listEntries(overrideRoot: overrideRoot)
    }

    private static func canDrain(into profile: ProfileResolution, sharedProfile: URL?) -> Bool {
        guard let sharedProfile else { return false }
        if profile.isSharedAppGroup { return true }
        // The legacy owner lock excludes migration. Extensions only open an initialized group profile.
        let files = FileManager.default
        do {
            let type = try files.attributesOfItem(atPath: sharedProfile.path)[.type] as? FileAttributeType
            guard type == .typeDirectory else { return type == .typeRegular }
            return files.isReadableFile(atPath: sharedProfile.path) && files.isExecutableFile(atPath: sharedProfile.path)
                && !UniSyncSharedContainer.hasProfileData(in: sharedProfile)
        } catch let error as CocoaError {
            return error.code == .fileNoSuchFile || error.code == .fileReadNoSuchFile
        } catch { return false }
    }

    static let manifestFileName = "manifest.json"
    static let filesDirectoryName = "files"
    private static let maxAutomaticAttempts = 3

    private static var encoder: JSONEncoder {
        let enc = JSONEncoder()
        enc.dateEncodingStrategy = .iso8601
        return enc
    }

    private static var decoder: JSONDecoder {
        let dec = JSONDecoder()
        dec.dateDecodingStrategy = .iso8601
        return dec
    }

    public static func createStagingDirectory(for entryID: UUID, overrideRoot: URL? = nil) throws -> URL {
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        let filesDir = paths.entries
            .appending(path: entryID.uuidString, directoryHint: .isDirectory)
            .appending(path: filesDirectoryName, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: filesDir, withIntermediateDirectories: true)
        return filesDir
    }

    /// Only direct transfers need file-backed text. Never put a private description into the file.
    static func stageTextTransfers(_ entry: SharedQueueEntry, overrideRoot: URL? = nil) throws -> [SharedAttachmentItem] {
        guard entry.destination == .directTransfer else { return entry.items }
        let directory = try createStagingDirectory(for: entry.id, overrideRoot: overrideRoot)
        return try entry.items.map { item in
            guard item.relativePath == nil else { return item }
            guard let text = item.text, !text.isEmpty else {
                throw SharedBridgeError(message: "This attachment has no transferable text.")
            }
            let name = "Clip-\(item.id.uuidString).txt"
            let data = Data(text.utf8)
            try data.write(to: directory.appending(path: name), options: .withoutOverwriting)
            return SharedAttachmentItem(id: item.id, kind: .file, relativePath: "files/\(name)",
                                        fileName: name, mimeType: "text/plain", byteSize: Int64(data.count))
        }
    }

    public static func discardStagingDirectory(for entryID: UUID, overrideRoot: URL? = nil) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        let entryDir = paths.entries.appending(path: entryID.uuidString, directoryHint: .isDirectory)
        _ = try? withQueueLock(paths.queueLock) {
            // Cancellation may race completion of an extension write.
            guard !FileManager.default.fileExists(atPath: entryDir.appending(path: manifestFileName).path) else { return }
            try? FileManager.default.removeItem(at: entryDir)
        }
    }

    public static func enqueue(_ entry: SharedQueueEntry, overrideRoot: URL? = nil) throws {
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        try withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: entry.id.uuidString, directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: entryDir, withIntermediateDirectories: true)
            let manifest = entryDir.appending(path: manifestFileName)
            guard !FileManager.default.fileExists(atPath: manifest.path) else {
                throw SharedBridgeError(message: "This share is already queued.")
            }
            try writeManifestAtomically(entry, to: manifest)
        }
        if overrideRoot == nil {
            UniSyncSharedContainer.postQueueChangedNotification()
        }
    }

    /// Safely stages local file/folder URLs into the App Group queue for offline direct-transfer
    /// handoff across one or more recipients (using security-scoped access, `NSFileCoordinator`,
    /// symlink rejection, and collision-safe deduplicated filenames).
    @discardableResult
    public static func enqueueDirectTransfer(
        urls: [URL],
        recipients: [SharedTransferRecipient],
        note: String? = nil,
        overrideRoot: URL? = nil
    ) throws -> SharedQueueEntry {
        guard !urls.isEmpty else {
            throw SendStageError.emptySelection
        }
        let cleanedRecipients = SharedQueueEntry(
            destination: .directTransfer,
            targetRecipients: recipients,
            items: []
        ).resolvedTargetRecipients
        guard !cleanedRecipients.isEmpty else {
            throw SharedBridgeError(message: "Choose at least one recipient device.")
        }

        let entryID = UUID()
        let filesDir = try createStagingDirectory(for: entryID, overrideRoot: overrideRoot)
        var stagedItems: [SharedAttachmentItem] = []

        do {
            for url in urls {
                let staged = try SendStageManager.stageItem(from: url, into: filesDir)
                let (kind, mimeType) = classifyStagedFile(at: staged.url)
                stagedItems.append(SharedAttachmentItem(
                    kind: kind,
                    relativePath: "\(filesDirectoryName)/\(staged.url.lastPathComponent)",
                    fileName: staged.url.lastPathComponent,
                    mimeType: mimeType,
                    byteSize: staged.byteSize
                ))
            }

            guard !stagedItems.isEmpty else {
                throw SendStageError.noReadableFiles
            }

            let trimmedNote = note?.trimmingCharacters(in: .whitespacesAndNewlines)
            let entry = SharedQueueEntry(
                id: entryID,
                createdAt: Date(),
                destination: .directTransfer,
                targetRecipients: cleanedRecipients,
                note: (trimmedNote?.isEmpty == false) ? trimmedNote : nil,
                tags: [],
                items: stagedItems,
                status: .queued
            )
            try enqueue(entry, overrideRoot: overrideRoot)
            return entry
        } catch {
            discardStagingDirectory(for: entryID, overrideRoot: overrideRoot)
            throw error
        }
    }

    public static func listEntries(overrideRoot: URL? = nil) -> [SharedQueueEntry] {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return [] }
        return (try? withQueueLock(paths.queueLock) {
            readAllEntriesUnlocked(entriesRoot: paths.entries)
        }) ?? []
    }

    /// Only the serial host drain holding the active profile lock may recover claims.
    /// The previous owner can no longer be importing, even if the claim is milliseconds old.
    public static func recoverInterruptedImports(staleAfter seconds: TimeInterval = 0, overrideRoot: URL? = nil) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        let now = Date()
        _ = try? withQueueLock(paths.queueLock) {
            for var entry in readAllEntriesUnlocked(entriesRoot: paths.entries) where entry.status == .importing {
                if seconds > 0, entry.destination == .clipboard,
                   now.timeIntervalSince(entry.lastAttemptAt ?? entry.createdAt) < seconds { continue }
                let entryDir = paths.entries.appending(path: entry.id.uuidString, directoryHint: .isDirectory)
                if entry.destination == .directTransfer {
                    if entry.resolvedTargetRecipients.isEmpty {
                        try? FileManager.default.removeItem(at: entryDir)
                        continue
                    }
                    entry.status = .failed
                    entry.errorMessage = "Sending was interrupted. Review the remaining devices."
                } else if !allStagedFilesExist(entry: entry, entryDir: entryDir) {
                    entry.status = .failed
                    entry.errorMessage = "The staged attachment files are no longer available."
                } else if entry.attempts >= maxAutomaticAttempts {
                    entry.status = .failed
                    entry.errorMessage = "Import was interrupted before completing. Tap Retry to try again."
                } else {
                    entry.status = .queued
                    entry.errorMessage = nil
                }
                try? writeManifestAtomically(entry, to: entryDir.appending(path: manifestFileName))
            }
        }
    }

    /// Atomically transitions the oldest `.queued` entry to `.importing` so concurrent drain triggers never double-import.
    public static func claimNextQueuedEntry(overrideRoot: URL? = nil) -> SharedQueueEntry? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return nil }
        return try? withQueueLock(paths.queueLock) {
            let entries = readAllEntriesUnlocked(entriesRoot: paths.entries)
            for var next in entries where next.status == .queued && !next.requiresSendConfirmation {
                let entryDir = paths.entries.appending(path: next.id.uuidString, directoryHint: .isDirectory)
                if next.destination == .directTransfer && next.pendingRecipients.isEmpty {
                    next.status = .failed
                    next.errorMessage = "No devices are available for a new offer."
                } else if !allStagedFilesExist(entry: next, entryDir: entryDir) {
                    next.status = .failed
                    next.errorMessage = "The staged attachment files could not be found."
                } else {
                    next.status = .importing
                    next.attempts += 1
                    next.lastAttemptAt = Date()
                    next.errorMessage = nil
                }
                try writeManifestAtomically(next, to: entryDir.appending(path: manifestFileName))
                if next.status == .importing { return next }
            }
            return nil
        }
    }

    /// Atomically transitions a specific `.queued` entry to `.importing` (used when the Share Extension attempts immediate delivery).
    public static func claimEntry(id: UUID, overrideRoot: URL? = nil) -> SharedQueueEntry? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return nil }
        return try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.destination == .clipboard, entry.status == .queued else { return nil }
            guard allStagedFilesExist(entry: entry, entryDir: entryDir) else {
                entry.status = .failed
                entry.errorMessage = "The staged attachment files could not be found."
                try? writeManifestAtomically(entry, to: manifestURL)
                return nil
            }
            entry.status = .importing
            entry.attempts += 1
            entry.lastAttemptAt = Date()
            entry.errorMessage = nil
            try writeManifestAtomically(entry, to: manifestURL)
            return entry
        }
    }

    /// Approve exactly the manifest the user reviewed. An old row cannot requeue a newer attempt.
    public static func confirmSend(_ reviewed: SharedQueueEntry, overrideRoot: URL? = nil) throws {
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        try withQueueLock(paths.queueLock) {
            let url = paths.entries.appending(path: reviewed.id.uuidString, directoryHint: .isDirectory).appending(path: manifestFileName)
            var entry = try decoder.decode(SharedQueueEntry.self, from: Data(contentsOf: url))
            guard entry == reviewed, entry.destination == .directTransfer,
                  entry.status == .failed || (entry.status == .queued && entry.requiresSendConfirmation),
                  !entry.pendingRecipients.isEmpty else {
                throw SharedBridgeError(message: "The queue changed. Review the remaining devices.")
            }
            entry.requiresSendConfirmation = false
            entry.status = .queued
            entry.errorMessage = nil
            try writeManifestAtomically(entry, to: url)
        }
    }

    /// Compare the claim generation under the process-shared lock. Sibling offers must
    /// always modify the latest manifest, never replace it with their initial snapshot.
    private static func updateClaim(
        _ claim: SharedQueueEntry,
        destination: SharedDestination = .directTransfer,
        overrideRoot: URL?,
        change: (inout SharedQueueEntry) throws -> Void
    ) throws {
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        try withQueueLock(paths.queueLock) {
            let dir = paths.entries.appending(path: claim.id.uuidString, directoryHint: .isDirectory)
            let url = dir.appending(path: manifestFileName)
            var entry = try decoder.decode(SharedQueueEntry.self, from: Data(contentsOf: url))
            guard entry.id == claim.id, claim.destination == destination, entry.destination == destination,
                  entry.status == .importing, entry.attempts == claim.attempts else {
                throw SharedBridgeError(message: "This transfer is no longer pending.")
            }
            try change(&entry)
            let finished = destination == .clipboard
                ? entry.items.isEmpty
                : entry.status == .failed && entry.resolvedTargetRecipients.isEmpty
            if finished {
                try FileManager.default.removeItem(at: dir)
            } else {
                try writeManifestAtomically(entry, to: url)
            }
        }
    }

    /// A later attachment can fail or be interrupted. Never replay the earlier captures or
    /// leave skipped content in the retry manifest.
    static func finishClipboardItem(_ item: SharedAttachmentItem?, claim: SharedQueueEntry, overrideRoot: URL?) throws {
        var remaining = false
        try updateClaim(claim, destination: .clipboard, overrideRoot: overrideRoot) { entry in
            // The final native file capture handles all remaining staged files together.
            if let item {
                entry.items.removeAll { $0.id == item.id }
            } else {
                entry.items.removeAll()
            }
            remaining = !entry.items.isEmpty
        }
        guard remaining, let item, item.kind == .image else { return }
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        let root = paths.entries.resolvingSymlinksInPath().appending(path: claim.id.uuidString)
        for path in [item.relativePath, item.thumbnailRelativePath].compactMap({ $0 }) {
            let url = root.appending(path: path)
            guard path == "files/\(url.lastPathComponent)",
                  url.resolvingSymlinksInPath().path == url.path else { continue }
            try? FileManager.default.removeItem(at: url)
        }
    }

    /// Reserve before the native call and checkpoint immediately after it. A crash or I/O
    /// failure in between leaves just this recipient on hold, including during bounded fan-out.
    static func offerQueuedFile(
        claim: SharedQueueEntry, peerId: String, overrideRoot: URL? = nil, send: () -> String
    ) -> String {
        do {
            try updateClaim(claim, overrideRoot: overrideRoot) { entry in
                guard entry.pendingRecipients.contains(where: { $0.deviceId == peerId }) else {
                    throw SharedBridgeError(message: "This device is no longer waiting.")
                }
                entry.unconfirmedPeerIds.insert(peerId)
            }
        } catch {
            return #"{"ok":false,"error":"Could not reserve this queued transfer."}"#
        }
        let raw = send()
        let response = SendOfferResponse.parse(raw, expectedPeerId: peerId)
        // A failed checkpoint conservatively keeps the reservation. Never downgrade a
        // successful native response, since its transfer ID protects the independent stage.
        try? updateClaim(claim, overrideRoot: overrideRoot) { entry in
            guard entry.unconfirmedPeerIds.contains(peerId) else { return }
            switch response {
            case .started:
                entry.removeStartedPeer(peerId)
                entry.unconfirmedPeerIds.remove(peerId)
            case .failed:
                entry.unconfirmedPeerIds.remove(peerId)
            case .unconfirmed:
                break
            }
        }
        return raw
    }

    static func finishDirectTransfer(
        _ claim: SharedQueueEntry, error: String? = nil, overrideRoot: URL? = nil
    ) throws {
        try updateClaim(claim, overrideRoot: overrideRoot) { entry in
            entry.status = .failed
            entry.errorMessage = error ?? (entry.pendingRecipients.isEmpty ? nil : "Some devices could not start the transfer.")
        }
    }

    /// A reviewed row is the only way to discard a direct transfer. Never discard
    /// a newer claim or a file that an earlier version of the extension may still be using.
    static func discardTransfer(
        _ reviewed: SharedQueueEntry, transfers: [NativeFileTransfer], overrideRoot: URL? = nil
    ) throws {
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        try withQueueLock(paths.queueLock) {
            let dir = paths.entries.appending(path: reviewed.id.uuidString, directoryHint: .isDirectory)
            let entry = try decoder.decode(SharedQueueEntry.self, from: Data(contentsOf: dir.appending(path: manifestFileName)))
            guard entry == reviewed, entry.destination == .directTransfer, entry.status != .importing else {
                throw SharedBridgeError(message: "The queue changed. Review the remaining devices.")
            }
            guard !transfers.contains(where: { $0.retainsStagedSources && entry.unconfirmedPeerIds.contains($0.peer_device_id) }) else {
                throw SharedBridgeError(message: "A transfer to this device still needs its files. Finish or cancel it before discarding.")
            }
            try FileManager.default.removeItem(at: dir)
        }
    }

    public static func markCompleted(id: UUID, overrideRoot: URL? = nil) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            guard let data = try? Data(contentsOf: entryDir.appending(path: manifestFileName)),
                  let entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.destination == .clipboard else { return }
            try? FileManager.default.removeItem(at: entryDir)
        }
    }

    public static func markFailed(id: UUID, message: String, overrideRoot: URL? = nil) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.destination == .clipboard else { return }
            entry.status = .failed
            entry.errorMessage = message
            try? writeManifestAtomically(entry, to: manifestURL)
        }
    }

    public static func requeueInterrupted(id: UUID, overrideRoot: URL? = nil) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.destination == .clipboard, entry.status == .importing else { return }
            entry.status = .queued
            try? writeManifestAtomically(entry, to: manifestURL)
        }
    }

    public static func retry(id: UUID, overrideRoot: URL? = nil) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.destination == .clipboard, entry.status == .failed else { return }
            entry.status = .queued
            entry.attempts = 0
            entry.errorMessage = nil
            try? writeManifestAtomically(entry, to: manifestURL)
        }
    }

    public static func remove(id: UUID, overrideRoot: URL? = nil) {
        markCompleted(id: id, overrideRoot: overrideRoot)
    }

    public static func resolveFileURL(entryID: UUID, relativePath: String, overrideRoot: URL? = nil) -> URL? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return nil }
        let entryRoot = paths.entries
            .appending(path: entryID.uuidString, directoryHint: .isDirectory)
            .standardizedFileURL
        let candidate = entryRoot.appending(path: relativePath).standardizedFileURL
        let prefix = entryRoot.path.hasSuffix("/") ? entryRoot.path : entryRoot.path + "/"
        guard candidate.path.hasPrefix(prefix) else { return nil }
        return candidate
    }

    private static func classifyStagedFile(at url: URL) -> (SharedAttachmentKind, String) {
        #if canImport(UniformTypeIdentifiers)
        let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .contentTypeKey])
        if values?.isDirectory == true {
            return (.file, "application/octet-stream")
        }
        let contentType = values?.contentType ?? UTType(filenameExtension: url.pathExtension)
        let mime = contentType?.preferredMIMEType ?? "application/octet-stream"
        if let contentType, contentType.conforms(to: .image) {
            return (.image, mime)
        }
        if let contentType, contentType.conforms(to: .movie) || contentType.conforms(to: .video) {
            return (.video, mime)
        }
        return (.file, mime)
        #else
        return (.file, "application/octet-stream")
        #endif
    }

    public static func saveRuntimeSnapshot(_ snapshot: SharedRuntimeSnapshot) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(),
              let data = try? encoder.encode(snapshot) else { return }
        var coordinatorError: NSError?
        NSFileCoordinator().coordinate(writingItemAt: paths.runtimeSnapshot, options: .forReplacing, error: &coordinatorError) { target in
            try? data.write(to: target, options: .atomic)
        }
    }

    public static func loadRuntimeSnapshot() -> SharedRuntimeSnapshot? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return nil }
        var coordinatorError: NSError?
        var snapshot: SharedRuntimeSnapshot?
        NSFileCoordinator().coordinate(readingItemAt: paths.runtimeSnapshot, options: .withoutChanges, error: &coordinatorError) { readable in
            if let data = try? Data(contentsOf: readable) {
                snapshot = try? decoder.decode(SharedRuntimeSnapshot.self, from: data)
            }
        }
        return snapshot
    }

    // MARK: - Internal helpers

    private static func readAllEntriesUnlocked(entriesRoot: URL) -> [SharedQueueEntry] {
        let manager = FileManager.default
        guard let children = try? manager.contentsOfDirectory(
            at: entriesRoot,
            includingPropertiesForKeys: [.isDirectoryKey],
            options: [.skipsHiddenFiles]
        ) else { return [] }
        var entries: [SharedQueueEntry] = []
        for dir in children {
            let manifestURL = dir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  let entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  UUID(uuidString: dir.lastPathComponent) == entry.id else {
                continue
            }
            entries.append(entry)
        }
        return entries.sorted { $0.createdAt < $1.createdAt }
    }

    private static func allStagedFilesExist(entry: SharedQueueEntry, entryDir: URL) -> Bool {
        let manager = FileManager.default
        let standardizedRoot = entryDir.standardizedFileURL.path
        let prefix = standardizedRoot.hasSuffix("/") ? standardizedRoot : standardizedRoot + "/"
        for item in entry.items {
            if let rel = item.relativePath {
                let candidate = entryDir.appending(path: rel).standardizedFileURL
                guard candidate.path.hasPrefix(prefix), manager.fileExists(atPath: candidate.path) else {
                    return false
                }
            }
        }
        return true
    }

    private static func writeManifestAtomically(_ entry: SharedQueueEntry, to manifestURL: URL) throws {
        let data = try encoder.encode(entry)
        var coordinatorError: NSError?
        var writeError: Error?
        NSFileCoordinator().coordinate(writingItemAt: manifestURL, options: .forReplacing, error: &coordinatorError) { target in
            do {
                try data.write(to: target, options: .atomic)
            } catch {
                writeError = error
            }
        }
        if let error = coordinatorError as Error? ?? writeError {
            throw error
        }
    }

    static func withQueueLock<T>(_ lockURL: URL, _ body: () throws -> T) throws -> T {
        let fd = open(lockURL.path, O_CREAT | O_RDWR, S_IRUSR | S_IWUSR)
        guard fd >= 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        defer {
            _ = UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_UN)
            close(fd)
        }
        if UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_EX) != 0 {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        return try body()
    }
}

// MARK: - Ephemeral App Group OTP Queue (Shortcuts / AppIntent background handoff)

public struct SharedOtpCaptureRequest: Codable, Identifiable, Equatable, Sendable {
    public var id: UUID
    public var input: OtpCaptureInput
    public var createdAt: Date

    public init(id: UUID = UUID(), input: OtpCaptureInput, createdAt: Date = Date()) {
        self.id = id
        self.input = input
        self.createdAt = createdAt
    }
}

/// Ephemeral, POSIX-locked App Group queue used by `CaptureOtpIntent` when the main UniSync app
/// is suspended and cannot immediately run the Rust engine.
///
/// Privacy invariant:
/// - Entries expire automatically after `maxLifetimeSeconds` (5 minutes) and are deleted on sight.
/// - Every drained entry is deleted immediately from disk once fed to `UniSyncIOSBridge.captureOtp`.
public enum SharedOtpQueue {
    private static let directoryName = "otp-queue"
    private static let lockFileName = "otp-queue.lock"
    private static let maxLifetimeSeconds: TimeInterval = 300

    static func isExpired(_ request: SharedOtpCaptureRequest, at now: Date = Date()) -> Bool {
        guard request.createdAt <= now, now.timeIntervalSince(request.createdAt) < maxLifetimeSeconds else { return true }
        let receivedAt = request.input.receivedAtMs == 0
            ? request.createdAt : Date(timeIntervalSince1970: Double(request.input.receivedAtMs) / 1000)
        let lifetime = OtpCapturePipeline.expiryHintSeconds(in: request.input.rawText).map(Double.init) ?? maxLifetimeSeconds
        return now < receivedAt || now >= receivedAt.addingTimeInterval(min(maxLifetimeSeconds, lifetime))
    }

    private static var encoder: JSONEncoder {
        let enc = JSONEncoder()
        enc.dateEncodingStrategy = .iso8601
        return enc
    }

    private static var decoder: JSONDecoder {
        let dec = JSONDecoder()
        dec.dateDecodingStrategy = .iso8601
        return dec
    }

    private static func queueDirectory(overrideRoot: URL? = nil) throws -> (dir: URL, lock: URL) {
        let base: URL
        if let overrideRoot {
            base = overrideRoot
        } else {
            let paths = try UniSyncSharedContainer.ensureSharedPaths()
            base = paths.root
        }
        let dir = base.appending(path: directoryName, directoryHint: .isDirectory)
        let lock = base.appending(path: lockFileName)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var mutableDir = dir
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? mutableDir.setResourceValues(values)
        return (dir, lock)
    }

    @discardableResult
    public static func enqueue(
        _ input: OtpCaptureInput,
        overrideRoot: URL? = nil,
        now: Date = Date()
    ) throws -> SharedOtpCaptureRequest {
        let (dir, lock) = try queueDirectory(overrideRoot: overrideRoot)
        let request = SharedOtpCaptureRequest(input: input, createdAt: now)
        try withLock(lock) {
            pruneExpiredUnlocked(in: dir, now: now)
            let data = try encoder.encode(request)
            let fileURL = dir.appending(path: "\(request.id.uuidString).json")
            try data.write(to: fileURL, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        }
        if overrideRoot == nil {
            UniSyncSharedContainer.postQueueChangedNotification()
        }
        return request
    }

    /// Reads non-expired OTP requests. The app keeps requests until the engine acknowledges capture.
    public static func drainAll(
        overrideRoot: URL? = nil,
        now: Date = Date(),
        removing: Bool = true
    ) -> [SharedOtpCaptureRequest] {
        guard let (dir, lock) = try? queueDirectory(overrideRoot: overrideRoot) else { return [] }
        return (try? withLock(lock) {
            let manager = FileManager.default
            guard let files = try? manager.contentsOfDirectory(
                at: dir,
                includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles]
            ) else {
                return []
            }
            var requests: [SharedOtpCaptureRequest] = []
            for file in files where file.pathExtension == "json" {
                guard let data = try? Data(contentsOf: file),
                      let req = try? decoder.decode(SharedOtpCaptureRequest.self, from: data),
                      !isExpired(req, at: now) else {
                    try? manager.removeItem(at: file)
                    continue
                }
                requests.append(req)
                if removing { try? manager.removeItem(at: file) }
            }
            return requests.sorted { $0.createdAt < $1.createdAt }
        }) ?? []
    }

    public static func acknowledge(_ id: UUID, overrideRoot: URL? = nil) throws {
        let (dir, lock) = try queueDirectory(overrideRoot: overrideRoot)
        try withLock(lock) {
            let file = dir.appending(path: "\(id.uuidString).json")
            if FileManager.default.fileExists(atPath: file.path) {
                try FileManager.default.removeItem(at: file)
            }
        }
    }

    public static func pendingCount(overrideRoot: URL? = nil, now: Date = Date()) -> Int {
        guard let (dir, lock) = try? queueDirectory(overrideRoot: overrideRoot) else { return 0 }
        return (try? withLock(lock) {
            pruneExpiredUnlocked(in: dir, now: now)
            let files = (try? FileManager.default.contentsOfDirectory(
                at: dir,
                includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles]
            )) ?? []
            return files.filter { $0.pathExtension == "json" }.count
        }) ?? 0
    }

    private static func pruneExpiredUnlocked(in dir: URL, now: Date) {
        let manager = FileManager.default
        guard let files = try? manager.contentsOfDirectory(
            at: dir,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        ) else { return }
        for file in files where file.pathExtension == "json" {
            guard let data = try? Data(contentsOf: file),
                  let req = try? decoder.decode(SharedOtpCaptureRequest.self, from: data),
                  !isExpired(req, at: now) else {
                try? manager.removeItem(at: file)
                continue
            }
        }
    }

    private static func withLock<T>(_ lockURL: URL, _ body: () throws -> T) throws -> T {
        let fd = open(lockURL.path, O_CREAT | O_RDWR, S_IRUSR | S_IWUSR)
        guard fd >= 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        defer {
            _ = UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_UN)
            close(fd)
        }
        if UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_EX) != 0 {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
        return try body()
    }
}

// MARK: - OTP Capture Pipeline (Shared by AppIntent, Shortcuts, and Tests)

public enum OtpCaptureOutcome: Equatable, Sendable {
    /// Stored on this iPhone. Delivery is only known once a device acknowledges it.
    case saved(item: PasteItem)
    case queuedForSync(serviceName: String?)
    case noCodeFound
    case failed(String)

    public var dialogMessage: String {
        switch self {
        case .saved(let item):
            if let service = item.otpInfo?.serviceName, !service.isEmpty {
                return "Saved verification code for \(service). It will sync when a device is reachable."
            }
            return "Saved verification code. It will sync when a device is reachable."
        case .queuedForSync(let service):
            if let service, !service.isEmpty {
                return "Saved verification code for \(service). It will sync when you open UniSync."
            }
            return "Saved verification code. It will sync when you open UniSync."
        case .noCodeFound:
            return "No verification code found"
        case .failed(let message):
            return message
        }
    }
}

public enum OtpCapturePipeline {
    /// Captures an incoming SMS/Email/Notification message locally via `UniSyncIOSBridge.captureOtp`,
    /// falling back safely to the App Group `SharedOtpQueue` if the main app engine is suspended.
    public static func capture(
        messageText: String,
        sender: String? = nil,
        channel: OtpChannel = .shortcut,
        defaultDeviceName: String? = nil,
        bridge: UniSyncIOSBridge = .shared,
        overrideQueueRoot: URL? = nil
    ) -> OtpCaptureOutcome {
        let trimmedText = messageText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedText.isEmpty else {
            return .noCodeFound
        }
        let cleanSender = sender?.trimmingCharacters(in: .whitespacesAndNewlines)
        let input = OtpCaptureInput(
            rawText: trimmedText,
            sender: (cleanSender?.isEmpty == false) ? cleanSender : nil,
            channel: channel
        )

        if bridge.available {
            let direct = decodeCaptureResponse(bridge.captureOtp(input))
            switch direct {
            case .saved(let item):
                return .saved(item: item)
            case .noCodeFound:
                return .noCodeFound
            case .engineUnavailable:
                // Main app engine is suspended; try transient lock-owned engine or fall back to App Group queue.
                if let transient = tryTransientEngineCapture(
                    input: input, bridge: bridge, defaultDeviceName: defaultDeviceName
                ) {
                    return transient
                }
            case .failed(let err):
                return .failed(err)
            }
        }

        // Pre-filter before queuing so non-OTP messages never touch disk in the App Group queue.
        guard let fallbackInfo = extractFallbackOtp(from: trimmedText, sender: input.sender, channel: channel) else {
            return .noCodeFound
        }

        // Only persist the code and a canonical duration the engine can read at the original receipt time.
        let expiry = expiryHintSeconds(in: trimmedText).map { ". Valid for \($0) seconds." } ?? ""
        let sanitizedInput = OtpCaptureInput(
            rawText: "Verification code: \(fallbackInfo.code)\(expiry)",
            sender: fallbackInfo.serviceName ?? input.sender,
            channel: channel,
            receivedAtMs: input.receivedAtMs
        )
        do {
            _ = try SharedOtpQueue.enqueue(sanitizedInput, overrideRoot: overrideQueueRoot)
            return .queuedForSync(serviceName: fallbackInfo.serviceName)
        } catch {
            return .failed("Could not queue verification code: \(error.localizedDescription)")
        }
    }

    private enum DirectDecodeResult {
        case saved(PasteItem)
        case noCodeFound
        case engineUnavailable
        case failed(String)
    }

    private static func decodeCaptureResponse(_ json: String) -> DirectDecodeResult {
        guard let data = json.data(using: .utf8),
              let result = try? JSONDecoder().decode(NativeResult<NativeRecord?>.self, from: data) else {
            return .engineUnavailable
        }
        if result.ok {
            if let record = result.data ?? nil {
                return .saved(record.item)
            }
            return .noCodeFound
        }
        let err = result.error ?? "Engine unavailable"
        let lower = err.lowercased()
        if lower.contains("not running") || lower.contains("unavailable") || lower.contains("not started")
            || lower.contains("interrupted") {
            return .engineUnavailable
        }
        return .failed(err)
    }

    private static func tryTransientEngineCapture(
        input: OtpCaptureInput,
        bridge: UniSyncIOSBridge,
        defaultDeviceName: String?
    ) -> OtpCaptureOutcome? {
        guard let directory = UniSyncSharedContainer.extensionProfileDirectoryIfInitialized(),
              let lock = try? DataDirOwnerLock.tryAcquire(in: directory, role: "ios-shortcut-intent") else {
            return nil
        }
        defer { lock.release() }

        // Starting with a different name publishes a Circle profile update.
        let savedName = UniSyncSharedContainer.sharedDefaults().string(forKey: "unisync.deviceName")?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let name = savedName?.isEmpty == false ? savedName : defaultDeviceName,
              !name.isEmpty else { return nil }

        UniSyncSharedContainer.hardenProfileDirectory(directory)
        // `start` fails when the Keychain can't be used right now; the App Group queue takes over.
        _ = bridge.registerSharedKeychainVault()
        if let receipt = UniSyncSharedContainer.loadMigrationReceipt(in: directory), !receipt.referencesRebased {
            let response = bridge.rebaseClipboardPaths(
                oldDir: receipt.legacyProfilePath,
                sharedDir: receipt.sharedProfilePath
            )
            guard let _: NativeRebasePathsResult = try? SharedNativeCapture.decode(response) else { return nil }
            UniSyncSharedContainer.markMigrationReferencesRebased(in: directory)
        }
        let response = bridge.start(dataDir: directory.path, deviceName: name, lowMemory: true)
        guard let start: NativeStart = try? SharedNativeCapture.decode(response) else { return nil }
        defer {
            if start.already_running != true { _ = bridge.stop() }
        }
        let captureResp = bridge.captureOtp(input)
        switch decodeCaptureResponse(captureResp) {
        case .saved(let item):
            // Give the engine a brief beat to flush encrypted sync frames if peers are online.
            Thread.sleep(forTimeInterval: 0.35)
            return .saved(item: item)
        case .noCodeFound:
            return .noCodeFound
        case .engineUnavailable:
            return nil
        case .failed(let err):
            return .failed(err)
        }
    }

    // Keep fallback durations and bounds aligned with unisync-core's parse_expiry_hint_secs.
    fileprivate static func expiryHintSeconds(in text: String) -> Int? {
        let explicit = text.firstMatch(of: #/(?i)(?:valid\s+for|expires?\s+in|good\s+for|for\s+the\s+next|within|válid[oa]\s+por|expira\s+en|valide\s+pendant|expire\s+dans|gültig\s+für|gueltig\s+fuer|läuft\s+in|in)\s+([0-9]{1,4})\s*(seconds?|secs?|s|minutes?|mins?|m|hours?|hrs?|h|minutos?|segundos?|secondes?|minuten?|sekunden?)\b/#)
        let loose = text.contains(#/(?i)expir|valid|timeout/#)
            ? text.firstMatch(of: #/(?i)\b([0-9]{1,4})\s*(seconds?|secs?|minutes?|mins?|hours?|hrs?)\b/#) : nil
        guard let match = explicit ?? loose ?? text.firstMatch(of: #/([0-9]{1,3})\s*(分钟|分鐘|分|秒|분|초)/#),
              let amount = Int(match.1), amount > 0 else { return nil }
        let seconds: Int
        switch match.2.lowercased().first {
        case "h": seconds = amount * 3600
        case "s", "秒", "초": seconds = amount
        default: seconds = amount * 60
        }
        return min(3600, max(60, seconds))
    }

    /// Lightweight local Swift OTP extractor used ONLY when the Rust FFI engine is unlinked
    /// (previews/unit tests) or suspended so non-OTP messages are never queued to disk.
    public static func extractFallbackOtp(
        from rawText: String,
        sender: String? = nil,
        channel: OtpChannel = .shortcut
    ) -> OtpInfo? {
        let lower = rawText.lowercased()
        let otpKeywords = [
            "verification code", "security code", "one-time", "one time",
            "passcode", "otp", "2fa", "auth code", "login code", "sign-in code",
            "sign in code", "confirm code", "code is", "code:", "pin is"
        ]
        guard otpKeywords.contains(where: { lower.contains($0) }) else {
            return nil
        }
        guard let code = codeNearestKeyword(in: rawText) else { return nil }
        let normalized = code.filter { $0.isLetter || $0.isNumber }
        guard normalized.count >= 4 else { return nil }

        let inferredService = inferServiceName(from: rawText, sender: sender)
        return OtpInfo(
            code: code,
            normalizedCode: normalized,
            serviceName: inferredService,
            channel: channel,
            senderLabel: sender,
            confidence: 88
        )
    }

    /// The number closest to a word such as "code" or "PIN", so a year or an order number elsewhere
    /// in the message is not taken for the code. Without a number nearby, the first one is used.
    private static func codeNearestKeyword(in text: String) -> String? {
        let whole = NSRange(text.startIndex..., in: text)
        func ranges(_ pattern: String, _ options: NSRegularExpression.Options = []) -> [NSRange] {
            (try? NSRegularExpression(pattern: pattern, options: options))?
                .matches(in: text, range: whole).map(\.range) ?? []
        }
        let candidates = ranges(#"(?<![A-Za-z0-9])(?:[A-Z]-)?\d{4,8}(?![A-Za-z0-9])"#)
        let keywords = ranges(#"\b(?:pass)?codes?\b|\botp\b|\bpin\b|\bverif\w*|\b2fa\b|\bone[- ]time\b"#, .caseInsensitive)
        func distance(_ candidate: NSRange) -> Int {
            keywords.map { word in
                max(candidate.location - NSMaxRange(word), word.location - NSMaxRange(candidate), 0)
            }.min() ?? .max
        }
        let nearest = candidates
            .map { (range: $0, distance: distance($0)) }
            .filter { $0.distance <= 40 }
            .min { $0.distance < $1.distance }
        guard let range = nearest?.range ?? candidates.first, let match = Range(range, in: text) else { return nil }
        return String(text[match])
    }

    private static func inferServiceName(from rawText: String, sender: String?) -> String? {
        if let sender {
            let trimmed = sender.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty && !trimmed.allSatisfy({ $0.isNumber || $0 == "+" || $0 == "-" || $0 == " " }) {
                if let atIdx = trimmed.firstIndex(of: "@") {
                    let domain = trimmed[trimmed.index(after: atIdx)...]
                    if let firstLabel = domain.split(separator: ".").first, !firstLabel.isEmpty {
                        return String(firstLabel).capitalized
                    }
                }
                return trimmed
            }
        }
        let knownServices = [
            "GitHub", "Google", "Apple", "Microsoft", "Amazon", "Stripe",
            "Chase", "PayPal", "Slack", "Discord", "Notion", "Cloudflare",
            "OpenAI", "Linear", "Figma", "Vercel", "AWS", "Okta", "Duo"
        ]
        for service in knownServices where rawText.localizedCaseInsensitiveContains(service) {
            return service
        }
        return nil
    }
}
