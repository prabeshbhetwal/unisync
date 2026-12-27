import Foundation

/// Keeps the list of interrupted transfers across launches, so closing UniSync does not hide that a file never arrived.
enum InterruptedTransferLog {
    private static let limit = 50
    private static let queue = DispatchQueue(label: "org.unisync.ios.interrupted-transfers", qos: .utility)

    private static var file: URL {
        URL.applicationSupportDirectory.appending(path: "interrupted-transfers.json", directoryHint: .notDirectory)
    }

    static func load() -> [InterruptedTransferRecord] {
        guard let data = try? Data(contentsOf: file) else { return [] }
        return (try? JSONDecoder().decode([InterruptedTransferRecord].self, from: data)) ?? []
    }

    static func save(_ records: [InterruptedTransferRecord]) {
        let kept = Array(records.prefix(limit))
        queue.async {
            guard let data = try? JSONEncoder().encode(kept) else { return }
            try? FileManager.default.createDirectory(at: URL.applicationSupportDirectory, withIntermediateDirectories: true)
            try? data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            UniSyncSharedContainer.applyStorageProtection(to: file)
        }
    }
}
