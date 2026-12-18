import Foundation

public struct StagedSendResult: Equatable, Sendable {
    public let stageDir: URL
    public let stagedPaths: [String]
    public let fileNames: [String]
    public let totalBytes: Int64
    public let failedCount: Int

    public init(
        stageDir: URL,
        stagedPaths: [String],
        fileNames: [String],
        totalBytes: Int64,
        failedCount: Int
    ) {
        self.stageDir = stageDir
        self.stagedPaths = stagedPaths
        self.fileNames = fileNames
        self.totalBytes = totalBytes
        self.failedCount = failedCount
    }
}

public enum SendStageError: LocalizedError, Equatable, Sendable {
    case emptySelection
    case cannotCreateStageDirectory(String)
    case noReadableFiles
    case unsupportedFileType
    case invalidFileName

    public var errorDescription: String? {
        switch self {
        case .emptySelection:
            return "Choose files or folders to send."
        case .cannotCreateStageDirectory(let detail):
            return "Couldn't create transfer staging directory: \(detail)"
        case .noReadableFiles:
            return "Couldn't read the selected files. Try picking them again."
        case .unsupportedFileType:
            return "Only regular files and folders can be sent."
        case .invalidFileName:
            return "A selected file has an invalid name."
        }
    }
}

/// Manages isolated per-send staging directories under `Application Support/UniSyncTransfers/<uuid>/`
/// with collision-safe deduplicated filenames, ref-counted multi-recipient ownership, retry retention
/// pins, and safe cleanup that preserves staged sources for active, resumable (`needs_sources`), and
/// unconfirmed outgoing offers.
public final class SendStageManager: @unchecked Sendable {
    public static let shared = SendStageManager(
        // The same engine journal can reopen under either process. Keep its sources
        // outside both the purgeable cache and the disposable queue entry.
        rootDirectory: (UniSyncSharedContainer.sharedRootURL() ?? URL.applicationSupportDirectory)
            .appending(path: "UniSyncTransfers", directoryHint: .isDirectory)
    )

    private struct Owners {
        var peersByTransfer: [String: String]
        var waitForIdle: Bool
        var retainTokens: Set<UUID>
    }

    private enum Entry {
        /// Protects the directory while copying files or fanning out offers before atomic bind.
        case staging
        case bound(Owners)
    }

    public let rootDirectory: URL
    private let lock = NSLock()
    private var pending: [URL: Entry] = [:]

    public init(rootDirectory: URL) {
        self.rootDirectory = rootDirectory
    }

    public var hasActiveStaging: Bool {
        withLock { !pending.isEmpty }
    }

    public func trackedStageCount() -> Int {
        withLock { pending.count }
    }

    public func isTracked(_ stageDir: URL) -> Bool {
        withLock { pending[Self.normalize(stageDir)] != nil }
    }

    public static func sanitizeFileName(_ raw: String?, fallbackPrefix: String = "unisync") -> String {
        if let raw {
            let replaced = String(raw.unicodeScalars.map { scalar -> Character in
                if scalar == "/" || scalar == "\\" || scalar == ":" || scalar == "\0"
                    || CharacterSet.controlCharacters.contains(scalar) {
                    return "_"
                }
                return Character(scalar)
            })
            let trimmed = replaced.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty && trimmed != "." && trimmed != ".." {
                return trimmed
            }
        }
        return "\(fallbackPrefix)-\(UUID().uuidString.prefix(8)).bin"
    }

    public static func uniqueTargetURL(in directory: URL, desiredName: String) -> URL {
        let manager = FileManager.default
        let existing = Set(
            ((try? manager.contentsOfDirectory(atPath: directory.path)) ?? []).map { $0.lowercased() }
        )
        let ext = (desiredName as NSString).pathExtension
        let base = ext.isEmpty ? desiredName : (desiredName as NSString).deletingPathExtension
        var candidateName = desiredName
        var suffix = 2
        while existing.contains(candidateName.lowercased())
            || manager.fileExists(atPath: directory.appending(path: candidateName).path) {
            candidateName = ext.isEmpty ? "\(base) (\(suffix))" : "\(base) (\(suffix)).\(ext)"
            suffix += 1
        }
        return directory.appending(path: candidateName)
    }

    /// Safely copies a single local file or directory URL into `directory` using security-scoped
    /// access and `NSFileCoordinator`, rejecting symlinks and deduplicating filenames.
    public static func stageItem(
        from source: URL,
        into directory: URL,
        suggestedName: String? = nil
    ) throws -> (url: URL, byteSize: Int64) {
        guard source.isFileURL else {
            throw SendStageError.unsupportedFileType
        }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let scoped = source.startAccessingSecurityScopedResource()
        defer {
            if scoped {
                source.stopAccessingSecurityScopedResource()
            }
        }

        guard try source.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true else {
            throw SendStageError.unsupportedFileType
        }
        let copiedURL: URL
        #if canImport(Darwin)
        var coordinatorError: NSError?
        var copyResult: Result<URL, Error>?
        NSFileCoordinator().coordinate(readingItemAt: source, options: .withoutChanges, error: &coordinatorError) { readable in
            copyResult = Result {
                try copyValidatedItem(from: readable, into: directory, suggestedName: suggestedName)
            }
        }
        if let coordinatorError {
            throw coordinatorError
        }
        guard let copyResult else {
            throw SendStageError.noReadableFiles
        }
        copiedURL = try copyResult.get()
        #else
        copiedURL = try copyValidatedItem(from: source, into: directory, suggestedName: suggestedName)
        #endif

        let byteSize = computeByteSize(at: copiedURL)
        return (copiedURL, byteSize)
    }

    /// Copies every readable file or directory URL into a new isolated stage directory with
    /// collision-safe deduplicated filenames. Per-URL read failures are counted in `failedCount`
    /// without aborting readable siblings. If no files succeed, the stage directory is discarded
    /// immediately before returning.
    /// Queued sends use requireAll so a partial copy can never consume the original manifest.
    public func stage(urls: [URL], requireAll: Bool = false) throws -> StagedSendResult {
        guard !urls.isEmpty else {
            throw SendStageError.emptySelection
        }

        let stageDir: URL = try withLock {
            let manager = FileManager.default
            do {
                try manager.createDirectory(at: rootDirectory, withIntermediateDirectories: true)
                UniSyncSharedContainer.applyStorageProtection(to: rootDirectory)
                let canonicalRoot = Self.normalize(rootDirectory)
                let candidate = canonicalRoot.appending(path: UUID().uuidString, directoryHint: .isDirectory)
                try manager.createDirectory(at: candidate, withIntermediateDirectories: false)
                UniSyncSharedContainer.applyStorageProtection(to: candidate)
                let canonicalStage = Self.normalize(candidate)
                pending[canonicalStage] = .staging
                return canonicalStage
            } catch {
                throw SendStageError.cannotCreateStageDirectory(error.localizedDescription)
            }
        }

        var stagedPaths: [String] = []
        var fileNames: [String] = []
        var totalBytes: Int64 = 0
        var failedCount = 0

        for url in urls {
            do {
                let staged = try Self.stageItem(from: url, into: stageDir)
                stagedPaths.append(staged.url.path)
                fileNames.append(staged.url.lastPathComponent)
                totalBytes += max(0, staged.byteSize)
            } catch {
                if requireAll {
                    bindOrDiscard(stageDir: stageDir, peersByTransfer: [:])
                    throw SharedBridgeError(message: "Couldn’t stage every file. Nothing was sent. Check available storage and try again.")
                }
                failedCount += 1
            }
        }

        if stagedPaths.isEmpty {
            bindOrDiscard(stageDir: stageDir, peersByTransfer: [:], waitForIdle: false, retainToken: nil)
        }

        return StagedSendResult(
            stageDir: stageDir,
            stagedPaths: stagedPaths,
            fileNames: fileNames,
            totalBytes: totalBytes,
            failedCount: failedCount
        )
    }

    /// Publishes all transfer owners and optional batch retry pin atomically.
    /// A single failed offer can never discard files still needed by another peer, an unconfirmed
    /// offer, or an active retry pin.
    public func bindOrDiscard(
        stageDir: URL,
        peersByTransfer: [String: String],
        waitForIdle: Bool = false,
        retainToken: UUID? = nil
    ) {
        withLock {
            let key = Self.normalize(stageDir)
            var mergedPeers: [String: String]
            var mergedWaitForIdle: Bool
            var mergedTokens: Set<UUID>

            if case .bound(let existing) = pending[key] {
                mergedPeers = existing.peersByTransfer
                mergedWaitForIdle = existing.waitForIdle || waitForIdle
                mergedTokens = existing.retainTokens
            } else {
                mergedPeers = [:]
                mergedWaitForIdle = waitForIdle
                mergedTokens = []
            }

            for (transferId, peerId) in peersByTransfer {
                let cleaned = transferId.trimmingCharacters(in: .whitespacesAndNewlines)
                if !cleaned.isEmpty {
                    mergedPeers[cleaned] = peerId
                }
            }
            if let retainToken {
                mergedTokens.insert(retainToken)
            }

            if !mergedPeers.isEmpty || mergedWaitForIdle || !mergedTokens.isEmpty {
                pending[key] = .bound(Owners(
                    peersByTransfer: mergedPeers,
                    waitForIdle: mergedWaitForIdle,
                    retainTokens: mergedTokens
                ))
            } else {
                pending.removeValue(forKey: key)
                try? FileManager.default.removeItem(at: key)
            }
        }
    }

    /// Acquires a temporary retention pin for an in-flight per-recipient retry offer so concurrent
    /// cleanup sweeps cannot remove the staged files before `finishRetryOffer` binds the new transfer.
    public func beginRetryOffer(stageDir: URL) -> UUID? {
        withLock {
            let key = Self.normalize(stageDir)
            guard case .bound(var owners) = pending[key],
                  FileManager.default.fileExists(atPath: key.path) else {
                return nil
            }
            let tempToken = UUID()
            owners.retainTokens.insert(tempToken)
            pending[key] = .bound(owners)
            return tempToken
        }
    }

    /// Completes a per-recipient retry offer atomically, releasing `tempToken` and binding any new
    /// `transferId` or `waitForIdle` guard.
    public func finishRetryOffer(
        stageDir: URL,
        tempToken: UUID,
        transferId: String?,
        peerId: String,
        waitForIdle: Bool
    ) {
        withLock {
            let key = Self.normalize(stageDir)
            guard case .bound(var owners) = pending[key] else {
                return
            }
            owners.retainTokens.remove(tempToken)
            if let transferId {
                let cleaned = transferId.trimmingCharacters(in: .whitespacesAndNewlines)
                if !cleaned.isEmpty {
                    owners.peersByTransfer[cleaned] = peerId
                }
            }
            if waitForIdle {
                owners.waitForIdle = true
            }

            if owners.peersByTransfer.isEmpty && owners.retainTokens.isEmpty && !owners.waitForIdle {
                pending.removeValue(forKey: key)
                try? FileManager.default.removeItem(at: key)
            } else {
                pending[key] = .bound(owners)
            }
        }
    }

    /// Releases a batch's retry retention pin (for example when every recipient completes or when
    /// the user dismisses the batch). If no transfers or idle guards remain, the staging directory
    /// is removed immediately.
    public func releaseRetainToken(
        _ token: UUID,
        for stageDir: URL,
        transfers: [NativeFileTransfer]? = nil,
        pairedPeerIds: (() -> Set<String>?)? = nil
    ) {
        withLock {
            let key = Self.normalize(stageDir)
            if case .bound(var owners) = pending[key] {
                owners.retainTokens.remove(token)
                if owners.peersByTransfer.isEmpty && owners.retainTokens.isEmpty && !owners.waitForIdle {
                    pending.removeValue(forKey: key)
                    try? FileManager.default.removeItem(at: key)
                } else {
                    pending[key] = .bound(owners)
                }
            }
            if let transfers {
                cleanupCompletedTransfersUnlocked(transfers, pairedPeerIds: pairedPeerIds ?? { nil })
            }
        }
    }

    /// Serializes reading native transfers with binding so a stale idle snapshot can never sweep
    /// a newer send. Returns `nil` without running cleanup when the engine is unavailable or fails.
    public func refreshTransfers(
        listTransfers: () -> String,
        fetchPairedPeerIds: () -> Set<String>? = { nil }
    ) -> [NativeFileTransfer]? {
        withLock {
            let json = listTransfers()
            guard let data = json.data(using: .utf8),
                  let result = try? JSONDecoder().decode(NativeResult<[NativeFileTransfer]>.self, from: data),
                  result.ok,
                  let transfers = result.data else {
                return nil
            }
            cleanupCompletedTransfersUnlocked(transfers, pairedPeerIds: fetchPairedPeerIds)
            return transfers
        }
    }

    /// Sweeps completed stage directories whose transfers are terminal and do not retain sources
    /// (`!needsSources`), while preserving active, resumable, unconfirmed, and retry-pinned stages.
    public func cleanupCompletedTransfers(
        _ transfers: [NativeFileTransfer],
        pairedPeerIds: () -> Set<String>? = { nil }
    ) {
        withLock {
            cleanupCompletedTransfersUnlocked(transfers, pairedPeerIds: pairedPeerIds)
        }
    }

    // MARK: - Internal helpers

    private func cleanupCompletedTransfersUnlocked(
        _ transfers: [NativeFileTransfer],
        pairedPeerIds: () -> Set<String>?
    ) {
        let byId = Dictionary(
            transfers.map { ($0.transfer_id, $0) },
            uniquingKeysWith: { _, latest in latest }
        )
        var cachedPaired: Set<String>?
        var didFetchPaired = false
        func resolvedPairedIds() -> Set<String>? {
            if !didFetchPaired {
                cachedPaired = pairedPeerIds()
                didFetchPaired = true
            }
            return cachedPaired
        }

        let idle = transfers.allSatisfy { !$0.retainsStagedSources }

        var dirsToDelete: [URL] = []
        let keys = Array(pending.keys)
        for dir in keys {
            guard case .bound(var owners) = pending[dir] else { continue }
            var remainingOwners: [String: String] = [:]
            for (transferId, peerId) in owners.peersByTransfer {
                if let transfer = byId[transferId] {
                    if !(transfer.isTerminal && !transfer.needsSources) {
                        remainingOwners[transferId] = peerId
                    }
                } else {
                    // A missing transfer alone is not proof of completion. Revocation removes
                    // its native receipt, so require confirmed non-membership before release.
                    let revoked = resolvedPairedIds().map { !$0.contains(peerId) } ?? false
                    if !revoked {
                        remainingOwners[transferId] = peerId
                    }
                }
            }
            owners.peersByTransfer = remainingOwners

            if owners.peersByTransfer.isEmpty && owners.retainTokens.isEmpty && (idle || !owners.waitForIdle) {
                pending.removeValue(forKey: dir)
                dirsToDelete.append(dir)
            } else {
                pending[dir] = .bound(owners)
            }
        }

        // Only sweep untracked stage directories (e.g. from a prior process) when confirmed idle.
        if idle {
            let manager = FileManager.default
            let canonicalRoot = Self.normalize(rootDirectory)
            if let children = try? manager.contentsOfDirectory(
                at: canonicalRoot,
                includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles]
            ) {
                for child in children {
                    // Remove an orphaned symlink itself, never the directory it points into.
                    if pending[Self.normalize(child)] == nil {
                        dirsToDelete.append(child)
                    }
                }
            }
        }

        for dir in dirsToDelete {
            try? FileManager.default.removeItem(at: dir)
        }
    }

    private func withLock<T>(_ body: () throws -> T) rethrows -> T {
        lock.lock()
        defer { lock.unlock() }
        return try body()
    }

    private static func normalize(_ dir: URL) -> URL {
        dir.resolvingSymlinksInPath().standardizedFileURL
    }

    private static func copyValidatedItem(
        from url: URL,
        into directory: URL,
        suggestedName: String?
    ) throws -> URL {
        let attributes = try url.resourceValues(forKeys: [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey])
        guard attributes.isSymbolicLink != true,
              attributes.isDirectory == true || attributes.isRegularFile == true else {
            throw SendStageError.unsupportedFileType
        }
        let rawName = (suggestedName?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
            ? suggestedName
            : url.lastPathComponent
        let desiredName = sanitizeFileName(rawName)
        let target = uniqueTargetURL(in: directory, desiredName: desiredName)
        let manager = FileManager.default
        do {
            try manager.copyItem(at: url, to: target)
            // Check the actual copy, including descendants. A folder can contain links
            // that would otherwise expose files outside the selected tree.
            var directories = attributes.isDirectory == true ? [target] : []
            let keys: Set<URLResourceKey> = [.isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey]
            while let directory = directories.popLast() {
                let contents = try manager.contentsOfDirectory(at: directory, includingPropertiesForKeys: Array(keys))
                for child in contents {
                    let values = try child.resourceValues(forKeys: keys)
                    guard values.isSymbolicLink != true, values.isDirectory == true || values.isRegularFile == true else {
                        throw SendStageError.unsupportedFileType
                    }
                    if values.isDirectory == true { directories.append(child) }
                }
            }
            return target
        } catch {
            try? manager.removeItem(at: target)
            throw error
        }
    }

    public static func computeByteSize(at url: URL) -> Int64 {
        let manager = FileManager.default
        let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .fileSizeKey])
        if values?.isDirectory != true {
            return Int64(values?.fileSize ?? 0)
        }
        var total: Int64 = 0
        if let enumerator = manager.enumerator(
            at: url,
            includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey]
        ) {
            for case let fileURL as URL in enumerator {
                if let fileValues = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
                   fileValues.isRegularFile == true {
                    total += Int64(fileValues.fileSize ?? 0)
                }
            }
        }
        return total
    }
}
