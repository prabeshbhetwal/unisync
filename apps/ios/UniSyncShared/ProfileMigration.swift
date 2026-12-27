import Foundation

/// Housekeeping around the one-time move of the profile into the shared App Group.
public extension UniSyncSharedContainer {
    private static let migrationStagingPrefix = "UniSync.migrating-"

    private static func legacyProfile(_ applicationSupport: URL) -> URL {
        applicationSupport.appending(path: "UniSync", directoryHint: .isDirectory)
    }

    /// Whether starting UniSync has to copy a whole profile first, which must not hold up the main thread.
    static func needsProfileMigration(
        applicationSupport: URL = URL.applicationSupportDirectory,
        sharedProfileOverride: URL? = nil
    ) -> Bool {
        guard let shared = sharedProfileOverride ?? sharedProfileDirectoryURL() else { return false }
        return !hasProfileData(in: shared) && hasProfileData(in: legacyProfile(applicationSupport))
    }

    /// Removes half-made copies left behind when iOS ended UniSync during the move.
    static func sweepAbandonedMigrations(
        olderThan age: TimeInterval = 3600, now: Date = Date(), sharedProfileOverride: URL? = nil
    ) {
        guard let parent = (sharedProfileOverride ?? sharedProfileDirectoryURL())?.deletingLastPathComponent(),
              let children = try? FileManager.default.contentsOfDirectory(
                at: parent, includingPropertiesForKeys: [.contentModificationDateKey]
              ) else { return }
        for child in children where child.lastPathComponent.hasPrefix(migrationStagingPrefix)
            && isStale(child, olderThan: age, now: now) {
            try? FileManager.default.removeItem(at: child)
        }
    }

    /// Deletes the pre-upgrade copy once the shared profile has opened and its file references were moved over.
    /// Call it with the receipt read before the engine started, so the shared profile has survived a full session.
    @discardableResult
    static func removeMigratedLegacyProfile(
        receipt: ProfileMigrationReceipt?,
        sharedProfile: URL,
        applicationSupport: URL = URL.applicationSupportDirectory
    ) -> Bool {
        let legacy = legacyProfile(applicationSupport)
        guard receipt?.referencesRebased == true, hasProfileData(in: sharedProfile), hasProfileData(in: legacy),
              legacy.standardizedFileURL != sharedProfile.standardizedFileURL,
              let lock = try? DataDirOwnerLock.tryAcquire(in: legacy, role: "ios-migration-cleanup") else { return false }
        defer { lock.release() }
        return (try? FileManager.default.removeItem(at: legacy)) != nil
    }

    static func isStale(_ url: URL, olderThan age: TimeInterval, now: Date) -> Bool {
        guard let modified = try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
        else { return false }
        return now.timeIntervalSince(modified) >= age
    }
}
