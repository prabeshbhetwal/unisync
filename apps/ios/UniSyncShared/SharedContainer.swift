import Foundation

#if canImport(Darwin)
import Darwin
#endif

public struct ProfileResolution: Equatable, Sendable {
    public let directory: URL
    public let isSharedAppGroup: Bool
    public let migratedFromLegacy: Bool
    public let legacySourcePath: String?
    public let diagnosticMessage: String?

    public init(
        directory: URL,
        isSharedAppGroup: Bool,
        migratedFromLegacy: Bool,
        legacySourcePath: String? = nil,
        diagnosticMessage: String? = nil
    ) {
        self.directory = directory
        self.isSharedAppGroup = isSharedAppGroup
        self.migratedFromLegacy = migratedFromLegacy
        self.legacySourcePath = legacySourcePath
        self.diagnosticMessage = diagnosticMessage
    }
}

public struct ProfileMigrationReceipt: Codable, Equatable, Sendable {
    public let legacyProfilePath: String
    public let sharedProfilePath: String
    public let migratedAt: Date
    public let referencesRebased: Bool
}

public enum UniSyncSharedContainer {
    public static let appGroupIdentifier = "group.org.unisync.shared"
    public static let queueChangedNotification = "org.unisync.ios.shareQueueChanged"
    public static let automaticClipboardSyncKey = "unisync.automaticClipboardSync"
    public static let autoAcceptTransfersKey = "unisync.autoAcceptTransfers"
    private static let identityFileName = "identity.vault"
    private static let databaseFileName = "unisync.db"
    private static let migrationReceiptFileName = "migration-receipt.json"

    public static func containerURL() -> URL? {
        #if DEBUG
        if let override = ProcessInfo.processInfo.environment["UNISYNC_TEST_APP_GROUP_DIR"], !override.isEmpty {
            let url = URL(fileURLWithPath: override, isDirectory: true)
            try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            return url
        }
        #endif
        return FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroupIdentifier)
    }

    public static var isAvailable: Bool {
        containerURL() != nil
    }

    public static func sharedDefaults() -> UserDefaults {
        if isAvailable, let suite = UserDefaults(suiteName: appGroupIdentifier) {
            return suite
        }
        return .standard
    }

    /// Preserves legacy `UserDefaults.standard` appearance keys the first time the shared App Group suite is used.
    public static func migrateLegacyAppearanceDefaultsIfNeeded(
        standard: UserDefaults = .standard,
        shared: UserDefaults = sharedDefaults()
    ) {
        guard shared !== standard else { return }
        for key in ["appearance.mode", "appearance.accent"] {
            if shared.string(forKey: key) == nil, let legacy = standard.string(forKey: key) {
                shared.set(legacy, forKey: key)
            }
        }
    }

    /// One-time migration of `automaticClipboardSync` from `UserDefaults.standard` into the shared App Group defaults.
    public static func migrateLegacyAutomaticClipboardSyncDefaultIfNeeded(
        standard: UserDefaults = .standard,
        shared: UserDefaults = sharedDefaults()
    ) {
        guard shared !== standard else { return }
        if shared.object(forKey: automaticClipboardSyncKey) == nil,
           let legacyValue = standard.object(forKey: automaticClipboardSyncKey) as? Bool {
            shared.set(legacyValue, forKey: automaticClipboardSyncKey)
        }
    }

    /// Excludes `directory` (and its sensitive files such as `identity.vault`, `unisync.db`, `blobs/`)
    /// from iCloud / Finder backups and enforces `FileProtectionType.completeUntilFirstUserAuthentication`.
    public static func hardenProfileDirectory(_ directory: URL) {
        let manager = FileManager.default
        if !manager.fileExists(atPath: directory.path) {
            try? manager.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        applyStorageProtection(to: directory)
        let sensitiveChildren = [
            identityFileName,
            databaseFileName,
            "\(databaseFileName)-wal",
            "\(databaseFileName)-shm",
            "blobs",
            "clipboard-imports",
        ]
        for child in sensitiveChildren {
            let childURL = directory.appending(path: child)
            if manager.fileExists(atPath: childURL.path) {
                applyStorageProtection(to: childURL)
            }
        }
    }

    static func applyStorageProtection(to url: URL) {
        var mutableURL = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? mutableURL.setResourceValues(values)
        #if os(iOS) || os(tvOS) || os(watchOS)
        try? FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: url.path
        )
        #endif
    }

    /// Invokes POSIX `flock`, retrying automatically if interrupted by a signal (`EINTR`).
    public static func flockRetryingEINTR(_ fd: Int32, _ operation: Int32) -> Int32 {
        #if canImport(Darwin)
        while true {
            let res = flock(fd, operation)
            if res == 0 || errno != EINTR {
                return res
            }
        }
        #else
        return 0
        #endif
    }

    public static func sharedRootURL() -> URL? {
        containerURL()?
            .appending(path: "Library", directoryHint: .isDirectory)
            .appending(path: "Application Support", directoryHint: .isDirectory)
            .appending(path: "UniSyncShared", directoryHint: .isDirectory)
    }

    /// Shared App Group engine profile directory (`<AppGroup>/Library/Application Support/UniSync`).
    public static func sharedProfileDirectoryURL() -> URL? {
        containerURL()?
            .appending(path: "Library", directoryHint: .isDirectory)
            .appending(path: "Application Support", directoryHint: .isDirectory)
            .appending(path: "UniSync", directoryHint: .isDirectory)
    }

    /// Returns the shared App Group profile directory ONLY if the main app has already initialized
    /// or migrated `identity.vault` there.
    ///
    /// The Share Extension must never bootstrap a brand-new `identity.vault` in the App Group before
    /// the main app migrates a pre-upgrade identity from the legacy app sandbox.
    public static func extensionProfileDirectoryIfInitialized() -> URL? {
        guard let dir = sharedProfileDirectoryURL(), hasProfileData(in: dir) else {
            return nil
        }
        return dir
    }

    public struct SharedPaths: Sendable {
        public let root: URL
        public let queueRoot: URL
        public let entries: URL
        public let queueLock: URL
        public let runtimeSnapshot: URL

        public init(root: URL, queueRoot: URL, entries: URL, queueLock: URL, runtimeSnapshot: URL) {
            self.root = root
            self.queueRoot = queueRoot
            self.entries = entries
            self.queueLock = queueLock
            self.runtimeSnapshot = runtimeSnapshot
        }
    }

    public static func ensureSharedPaths(overrideRoot: URL? = nil) throws -> SharedPaths {
        guard let root = overrideRoot ?? sharedRootURL() else {
            throw SharedContainerError.appGroupUnavailable
        }
        let manager = FileManager.default
        let queueRoot = root.appending(path: "share-queue", directoryHint: .isDirectory)
        let entries = queueRoot.appending(path: "entries", directoryHint: .isDirectory)
        let queueLock = queueRoot.appending(path: "queue.lock", directoryHint: .notDirectory)
        let runtimeSnapshot = root.appending(path: "runtime-state.json", directoryHint: .notDirectory)

        try manager.createDirectory(at: entries, withIntermediateDirectories: true)
        applyStorageProtection(to: root)
        applyStorageProtection(to: queueRoot)

        return SharedPaths(
            root: root,
            queueRoot: queueRoot,
            entries: entries,
            queueLock: queueLock,
            runtimeSnapshot: runtimeSnapshot
        )
    }

    /// Resolves the main app's engine profile directory and safely migrates any pre-upgrade identity/database
    /// from `<AppContainer>/Library/Application Support/UniSync` into the shared App Group container.
    ///
    /// Safety guarantees:
    /// - If the App Group entitlement is unavailable (for example, an unsigned build or mismatched signing team),
    ///   falls back cleanly to the legacy app container without touching pre-upgrade data.
    /// - Copies into a staging sibling first and atomically swaps into place, leaving the legacy directory intact
    ///   as a preserved backup (which also keeps pre-upgrade `local_ref_path` entries readable in the main app).
    /// - Writes `migration-receipt.json` recording old/new paths for any optional offline reference rebase pass.
    public static func resolveAndMigrateMainAppProfileDirectory(
        applicationSupport: URL = URL.applicationSupportDirectory,
        sharedProfileOverride: URL? = nil
    ) -> ProfileResolution {
        let legacyDir = applicationSupport.appending(path: "UniSync", directoryHint: .isDirectory)
        guard let groupDir = sharedProfileOverride ?? sharedProfileDirectoryURL() else {
            hardenProfileDirectory(legacyDir)
            return ProfileResolution(
                directory: legacyDir,
                isSharedAppGroup: false,
                migratedFromLegacy: false,
                diagnosticMessage: SharedContainerError.appGroupUnavailable.localizedDescription
            )
        }

        if hasProfileData(in: groupDir) {
            hardenProfileDirectory(groupDir)
            return ProfileResolution(
                directory: groupDir,
                isSharedAppGroup: true,
                migratedFromLegacy: false
            )
        }

        if hasProfileData(in: legacyDir) {
            do {
                try copyLegacyProfileToSharedGroup(from: legacyDir, to: groupDir)
                hardenProfileDirectory(groupDir)
                // The old copy stays until the shared one has proved itself. Keep it out of backups meanwhile.
                applyStorageProtection(to: legacyDir)
                return ProfileResolution(
                    directory: groupDir,
                    isSharedAppGroup: true,
                    migratedFromLegacy: true,
                    legacySourcePath: legacyDir.path
                )
            } catch {
                hardenProfileDirectory(legacyDir)
                // Preserve pre-upgrade data by falling back safely to legacyDir on any copy/IO failure.
                return ProfileResolution(
                    directory: legacyDir,
                    isSharedAppGroup: false,
                    migratedFromLegacy: false,
                    legacySourcePath: legacyDir.path,
                    diagnosticMessage: "Preserved pre-upgrade local profile after migration error: \(error.localizedDescription)"
                )
            }
        }

        do {
            try FileManager.default.createDirectory(at: groupDir, withIntermediateDirectories: true)
            hardenProfileDirectory(groupDir)
            return ProfileResolution(
                directory: groupDir,
                isSharedAppGroup: true,
                migratedFromLegacy: false
            )
        } catch {
            hardenProfileDirectory(legacyDir)
            return ProfileResolution(
                directory: legacyDir,
                isSharedAppGroup: false,
                migratedFromLegacy: false,
                diagnosticMessage: "Could not prepare App Group profile directory: \(error.localizedDescription)"
            )
        }
    }

    public static func hasProfileData(in directory: URL) -> Bool {
        let manager = FileManager.default
        let identity = directory.appending(path: identityFileName).path
        let database = directory.appending(path: databaseFileName).path
        return manager.fileExists(atPath: identity) || manager.fileExists(atPath: database)
    }

    public static func loadMigrationReceipt(in directory: URL) -> ProfileMigrationReceipt? {
        let receiptURL = directory.appending(path: migrationReceiptFileName)
        guard let data = try? Data(contentsOf: receiptURL) else { return nil }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try? decoder.decode(ProfileMigrationReceipt.self, from: data)
    }

    public static func markMigrationReferencesRebased(in directory: URL) {
        guard let existing = loadMigrationReceipt(in: directory), !existing.referencesRebased else { return }
        let updated = ProfileMigrationReceipt(
            legacyProfilePath: existing.legacyProfilePath,
            sharedProfilePath: existing.sharedProfilePath,
            migratedAt: existing.migratedAt,
            referencesRebased: true
        )
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        if let data = try? encoder.encode(updated) {
            try? data.write(to: directory.appending(path: migrationReceiptFileName), options: .atomic)
        }
    }

    private static func copyLegacyProfileToSharedGroup(from legacyDir: URL, to groupDir: URL) throws {
        let manager = FileManager.default
        let legacyLock = try DataDirOwnerLock.tryAcquire(in: legacyDir, role: "ios-migration")
        defer { legacyLock.release() }

        let parent = groupDir.deletingLastPathComponent()
        try manager.createDirectory(at: parent, withIntermediateDirectories: true)

        let stagingDir = parent.appending(path: "UniSync.migrating-\(UUID().uuidString)", directoryHint: .isDirectory)
        try manager.createDirectory(at: stagingDir, withIntermediateDirectories: true)
        defer {
            if manager.fileExists(atPath: stagingDir.path) {
                try? manager.removeItem(at: stagingDir)
            }
        }

        let skipNames: Set<String> = ["instance.lock", "instance.owner", "instance.tmp"]
        let entries = try manager.contentsOfDirectory(
            at: legacyDir,
            includingPropertiesForKeys: [.isSymbolicLinkKey],
            options: []
        )
        for sourceItem in entries {
            let name = sourceItem.lastPathComponent
            if skipNames.contains(name) { continue }
            let targetItem = stagingDir.appending(path: name)
            try manager.copyItem(at: sourceItem, to: targetItem)
        }

        // Verify critical pre-upgrade files exist in staging before committing the swap.
        for critical in [identityFileName, databaseFileName] {
            let src = legacyDir.appending(path: critical)
            if manager.fileExists(atPath: src.path) {
                let dst = stagingDir.appending(path: critical)
                guard manager.fileExists(atPath: dst.path) else {
                    throw SharedContainerError.migrationVerificationFailed(critical)
                }
            }
        }

        let receipt = ProfileMigrationReceipt(
            legacyProfilePath: legacyDir.path,
            sharedProfilePath: groupDir.path,
            migratedAt: Date(),
            referencesRebased: false
        )
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        let receiptData = try encoder.encode(receipt)
        try receiptData.write(to: stagingDir.appending(path: migrationReceiptFileName), options: .atomic)

        // Exclude transient clipboard-imports inside the migrated directory from iCloud backup.
        let migratedImports = stagingDir.appending(path: "clipboard-imports", directoryHint: .isDirectory)
        if manager.fileExists(atPath: migratedImports.path) {
            var excluded = migratedImports
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try? excluded.setResourceValues(values)
        }

        if manager.fileExists(atPath: groupDir.path) {
            guard !hasProfileData(in: groupDir) else {
                // Another process completed migration first; keep the existing shared profile.
                return
            }
            try manager.removeItem(at: groupDir)
        }
        try manager.moveItem(at: stagingDir, to: groupDir)
    }

    public static func postQueueChangedNotification() {
        #if canImport(CoreFoundation)
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        let name = CFNotificationName(queueChangedNotification as CFString)
        CFNotificationCenterPostNotification(center, name, nil, nil, true)
        #endif
    }
}

public enum SharedContainerError: LocalizedError, Sendable {
    case appGroupUnavailable
    case invalidPath
    case lockBusy(role: String, pid: Int32?)
    case migrationVerificationFailed(String)

    public var errorDescription: String? {
        switch self {
        case .appGroupUnavailable:
            return "Shared UniSync App Group (\(UniSyncSharedContainer.appGroupIdentifier)) is not enabled for this build."
        case .invalidPath:
            return "The shared attachment path was invalid."
        case .lockBusy(let role, let pid):
            if let pid {
                return "UniSync data directory is currently owned by \(role) (pid \(pid))."
            }
            return "UniSync data directory is currently owned by \(role)."
        case .migrationVerificationFailed(let fileName):
            return "Could not verify migrated profile file \(fileName)."
        }
    }
}

/// Cross-process Darwin notification observer for waking the active main app when the Share Extension enqueues an item.
public final class ShareQueueDarwinObserver: @unchecked Sendable {
    private let handler: @Sendable () -> Void
    private var registered = false

    public init(handler: @escaping @Sendable () -> Void) {
        self.handler = handler
        #if canImport(CoreFoundation)
        let center = CFNotificationCenterGetDarwinNotifyCenter()
        let observer = Unmanaged.passUnretained(self).toOpaque()
        CFNotificationCenterAddObserver(
            center,
            observer,
            { _, observer, _, _, _ in
                guard let observer else { return }
                let instance = Unmanaged<ShareQueueDarwinObserver>.fromOpaque(observer).takeUnretainedValue()
                instance.handler()
            },
            UniSyncSharedContainer.queueChangedNotification as CFString,
            nil,
            .deliverImmediately
        )
        registered = true
        #endif
    }

    deinit {
        #if canImport(CoreFoundation)
        if registered {
            let center = CFNotificationCenterGetDarwinNotifyCenter()
            let observer = Unmanaged.passUnretained(self).toOpaque()
            CFNotificationCenterRemoveObserver(center, observer, nil, nil)
        }
        #endif
    }
}

/// Exclusive data-directory owner lock matching `crates/unisync-presence`'s `instance.lock` / `instance.owner` protocol.
///
/// Acquires a non-blocking POSIX `flock` on `instance.lock` and atomically publishes `role=<role>\npid=<pid>\n` in
/// `instance.owner`. Prevents concurrent profile mutation across processes without deleting or migrating `unisync.db`.
public final class DataDirOwnerLock: @unchecked Sendable {
    private static let lockFileName = "instance.lock"
    private static let ownerFileName = "instance.owner"

    private let lockQueue = DispatchQueue(label: "org.unisync.ios.owner-lock")
    private var fd: Int32
    private let ownerPath: URL
    private let role: String
    private let pid: Int32

    private init(fd: Int32, ownerPath: URL, role: String, pid: Int32) {
        self.fd = fd
        self.ownerPath = ownerPath
        self.role = role
        self.pid = pid
    }

    /// Allow a minimised host to finish releasing the shared profile. Only lock contention is retryable.
    static func acquireForShareExtension(in profile: URL) async throws -> DataDirOwnerLock {
        for _ in 0..<5 {
            try Task.checkCancellation()
            do {
                return try DataDirOwnerLock.tryAcquire(in: profile, role: "ios-share-extension")
            } catch SharedContainerError.lockBusy {
                try await Task.sleep(for: .milliseconds(250))
            }
        }
        try Task.checkCancellation()
        return try DataDirOwnerLock.tryAcquire(in: profile, role: "ios-share-extension")
    }

    public static func tryAcquire(in directory: URL, role: String) throws -> DataDirOwnerLock {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let lockURL = directory.appending(path: lockFileName, directoryHint: .notDirectory)
        let ownerURL = directory.appending(path: ownerFileName, directoryHint: .notDirectory)

        let fd = open(lockURL.path, O_CREAT | O_RDWR, S_IRUSR | S_IWUSR)
        guard fd >= 0 else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }

        if UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_EX | LOCK_NB) != 0 {
            let err = errno
            close(fd)
            if err == EWOULDBLOCK {
                let (busyRole, busyPID) = readOwnerMetadata(at: ownerURL)
                throw SharedContainerError.lockBusy(role: busyRole, pid: busyPID)
            }
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(err))
        }

        let currentPID = getpid()
        do {
            try writeOwnerFile(at: ownerURL, role: role, pid: currentPID)
        } catch {
            _ = UniSyncSharedContainer.flockRetryingEINTR(fd, LOCK_UN)
            close(fd)
            throw error
        }

        return DataDirOwnerLock(fd: fd, ownerPath: ownerURL, role: role, pid: currentPID)
    }

    public func release() {
        lockQueue.sync {
            guard fd >= 0 else { return }
            let currentFD = fd
            fd = -1
            if Self.ownerFileMatches(at: ownerPath, role: role, pid: pid) {
                try? FileManager.default.removeItem(at: ownerPath)
            }
            _ = UniSyncSharedContainer.flockRetryingEINTR(currentFD, LOCK_UN)
            close(currentFD)
        }
    }

    deinit {
        release()
    }

    private static func writeOwnerFile(at ownerURL: URL, role: String, pid: Int32) throws {
        let tmpURL = ownerURL.deletingPathExtension().appendingPathExtension("tmp")
        let body = Data("role=\(role)\npid=\(pid)\n".utf8)
        try body.write(to: tmpURL, options: .atomic)
        let manager = FileManager.default
        if manager.fileExists(atPath: ownerURL.path) {
            _ = try manager.replaceItemAt(ownerURL, withItemAt: tmpURL)
        } else {
            try manager.moveItem(at: tmpURL, to: ownerURL)
        }
    }

    private static func readOwnerMetadata(at ownerURL: URL) -> (String, Int32?) {
        guard let text = try? String(contentsOf: ownerURL, encoding: .utf8),
              let parsed = parseOwner(text) else {
            return ("another process", nil)
        }
        return parsed
    }

    private static func ownerFileMatches(at ownerURL: URL, role: String, pid: Int32) -> Bool {
        guard let text = try? String(contentsOf: ownerURL, encoding: .utf8),
              let parsed = parseOwner(text) else {
            return false
        }
        return parsed.0 == role && parsed.1 == pid
    }

    private static func parseOwner(_ text: String) -> (String, Int32?)? {
        var role: String?
        var pid: Int32?
        for line in text.split(whereSeparator: \.isNewline) {
            if line.hasPrefix("role=") {
                role = String(line.dropFirst("role=".count)).trimmingCharacters(in: .whitespacesAndNewlines)
            } else if line.hasPrefix("pid=") {
                pid = Int32(String(line.dropFirst("pid=".count)).trimmingCharacters(in: .whitespacesAndNewlines))
            }
        }
        guard let role, !role.isEmpty else { return nil }
        return (role, pid)
    }
}
