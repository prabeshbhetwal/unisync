import Foundation

public extension SharedImportQueue {
    /// Deletes attachments staged by a share that ended before it was queued. Such folders have no
    /// manifest. A share still in progress has none either, so recent folders are left alone.
    static func sweepAbandonedStaging(
        olderThan age: TimeInterval = 3600, now: Date = Date(), overrideRoot: URL? = nil
    ) {
        guard let paths = try? UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot) else { return }
        _ = try? withQueueLock(paths.queueLock) {
            let manager = FileManager.default
            let folders = try manager.contentsOfDirectory(
                at: paths.entries, includingPropertiesForKeys: [.contentModificationDateKey], options: [.skipsHiddenFiles]
            )
            for folder in folders where UUID(uuidString: folder.lastPathComponent) != nil
                && !manager.fileExists(atPath: folder.appending(path: manifestFileName).path) {
                // The folder itself keeps its creation date while files are still being written inside "files".
                let newest = [folder, folder.appending(path: filesDirectoryName)]
                guard newest.allSatisfy({
                    !manager.fileExists(atPath: $0.path) || UniSyncSharedContainer.isStale($0, olderThan: age, now: now)
                }) else { continue }
                try? manager.removeItem(at: folder)
            }
        }
    }
}
