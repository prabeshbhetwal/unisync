import Foundation

/// Only UUID directories created for reusable clipboard exports. Never delete
/// paths from a receipt or the in-memory URL list, which can include imports.
struct ClipboardMaterializationCache: Sendable {
    let cacheDirectory: URL

    private var root: URL {
        cacheDirectory.appending(path: "clipboard-materialized", directoryHint: .isDirectory)
    }

    func directory(for id: UUID) -> URL {
        root.appending(path: id.uuidString, directoryHint: .isDirectory)
    }

    func purge(_ ids: Set<UUID>?) throws {
        let manager = FileManager.default
        guard manager.fileExists(atPath: root.path) else { return }
        for folder in [cacheDirectory, root] {
            guard try folder.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink != true else {
                throw CocoaError(.fileWriteNoPermission)
            }
        }
        let keys: Set<URLResourceKey> = [.isDirectoryKey, .isSymbolicLinkKey]
        let entries = try manager.contentsOfDirectory(at: root, includingPropertiesForKeys: Array(keys))
        for entry in entries {
            guard let id = UUID(uuidString: entry.lastPathComponent), ids?.contains(id) ?? true else { continue }
            let values = try entry.resourceValues(forKeys: keys)
            guard values.isDirectory == true, values.isSymbolicLink != true else { continue }
            try manager.removeItem(at: entry)
        }
    }
}
