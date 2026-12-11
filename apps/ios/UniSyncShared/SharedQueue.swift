import Foundation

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

public struct SharedQueueEntry: Codable, Identifiable, Equatable, Sendable {
    public var id: UUID
    public var createdAt: Date
    public var destination: SharedDestination
    public var targetPeerId: String?
    public var targetPeerName: String?
    public var note: String?
    public var tags: [String]
    public var items: [SharedAttachmentItem]
    public var status: SharedQueueEntryStatus
    public var attempts: Int
    public var lastAttemptAt: Date?
    public var errorMessage: String?

    public init(
        id: UUID = UUID(),
        createdAt: Date = Date(),
        destination: SharedDestination = .clipboard,
        targetPeerId: String? = nil,
        targetPeerName: String? = nil,
        note: String? = nil,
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
        self.targetPeerId = targetPeerId
        self.targetPeerName = targetPeerName
        self.note = note
        self.tags = tags
        self.items = items
        self.status = status
        self.attempts = attempts
        self.lastAttemptAt = lastAttemptAt
        self.errorMessage = errorMessage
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
/// `manifest.json` under a POSIX `flock` + `NSFileCoordinator` critical section, without ever
/// opening or mutating the main app's SQLCipher database or device identity.
public enum SharedImportQueue {
    private static let manifestFileName = "manifest.json"
    private static let filesDirectoryName = "files"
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

    public static func createStagingDirectory(for entryID: UUID) throws -> URL {
        let paths = try UniSyncSharedContainer.ensureSharedPaths()
        let filesDir = paths.entries
            .appending(path: entryID.uuidString, directoryHint: .isDirectory)
            .appending(path: filesDirectoryName, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: filesDir, withIntermediateDirectories: true)
        return filesDir
    }

    public static func discardStagingDirectory(for entryID: UUID) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return }
        let entryDir = paths.entries.appending(path: entryID.uuidString, directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: entryDir)
    }

    public static func enqueue(_ entry: SharedQueueEntry) throws {
        let paths = try UniSyncSharedContainer.ensureSharedPaths()
        try withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: entry.id.uuidString, directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: entryDir, withIntermediateDirectories: true)
            try writeManifestAtomically(entry, to: entryDir.appending(path: manifestFileName))
        }
        UniSyncSharedContainer.postQueueChangedNotification()
    }

    public static func listEntries() -> [SharedQueueEntry] {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return [] }
        return (try? withQueueLock(paths.queueLock) {
            readAllEntriesUnlocked(entriesRoot: paths.entries)
        }) ?? []
    }

    /// Recovers entries left in `.importing` when iOS suspended or terminated the main app mid-import.
    public static func recoverInterruptedImports(staleAfter seconds: TimeInterval = 30) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return }
        let now = Date()
        _ = try? withQueueLock(paths.queueLock) {
            for var entry in readAllEntriesUnlocked(entriesRoot: paths.entries) where entry.status == .importing {
                let reference = entry.lastAttemptAt ?? entry.createdAt
                guard now.timeIntervalSince(reference) >= seconds else { continue }
                let entryDir = paths.entries.appending(path: entry.id.uuidString, directoryHint: .isDirectory)
                if !allStagedFilesExist(entry: entry, entryDir: entryDir) {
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
    public static func claimNextQueuedEntry() -> SharedQueueEntry? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return nil }
        return try? withQueueLock(paths.queueLock) {
            let entries = readAllEntriesUnlocked(entriesRoot: paths.entries)
            guard var next = entries.first(where: { $0.status == .queued }) else { return nil }
            let entryDir = paths.entries.appending(path: next.id.uuidString, directoryHint: .isDirectory)
            guard allStagedFilesExist(entry: next, entryDir: entryDir) else {
                next.status = .failed
                next.errorMessage = "The staged attachment files could not be found."
                try? writeManifestAtomically(next, to: entryDir.appending(path: manifestFileName))
                return nil
            }
            next.status = .importing
            next.attempts += 1
            next.lastAttemptAt = Date()
            next.errorMessage = nil
            try writeManifestAtomically(next, to: entryDir.appending(path: manifestFileName))
            return next
        }
    }

    /// Atomically transitions a specific `.queued` entry to `.importing` (used when the Share Extension attempts immediate delivery).
    public static func claimEntry(id: UUID) -> SharedQueueEntry? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return nil }
        return try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.status == .queued else { return nil }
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

    public static func markCompleted(id: UUID) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            try? FileManager.default.removeItem(at: entryDir)
        }
    }

    public static func markFailed(id: UUID, message: String) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data) else { return }
            entry.status = .failed
            entry.errorMessage = message
            try? writeManifestAtomically(entry, to: manifestURL)
        }
    }

    public static func requeueInterrupted(id: UUID) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data),
                  entry.status == .importing else { return }
            entry.status = .queued
            try? writeManifestAtomically(entry, to: manifestURL)
        }
    }

    public static func retry(id: UUID) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let entryDir = paths.entries.appending(path: id.uuidString, directoryHint: .isDirectory)
            let manifestURL = entryDir.appending(path: manifestFileName)
            guard let data = try? Data(contentsOf: manifestURL),
                  var entry = try? decoder.decode(SharedQueueEntry.self, from: data) else { return }
            entry.status = .queued
            entry.attempts = 0
            entry.errorMessage = nil
            try? writeManifestAtomically(entry, to: manifestURL)
        }
    }

    public static func remove(id: UUID) {
        markCompleted(id: id)
    }

    public static func resolveFileURL(entryID: UUID, relativePath: String) -> URL? {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths() else { return nil }
        let entryRoot = paths.entries
            .appending(path: entryID.uuidString, directoryHint: .isDirectory)
            .standardizedFileURL
        let candidate = entryRoot.appending(path: relativePath).standardizedFileURL
        let prefix = entryRoot.path.hasSuffix("/") ? entryRoot.path : entryRoot.path + "/"
        guard candidate.path.hasPrefix(prefix) else { return nil }
        return candidate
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
                  let entry = try? decoder.decode(SharedQueueEntry.self, from: data) else {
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

    private static func withQueueLock<T>(_ lockURL: URL, _ body: () throws -> T) throws -> T {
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
