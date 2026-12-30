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
        write(kept, to: file)
    }

    private static var pendingTextFile: URL {
        URL.applicationSupportDirectory.appending(path: "pending-transfer-text.json", directoryHint: .notDirectory)
    }

    static func loadPendingText() -> [CompanionTextCheckpoint] {
        guard let data = try? Data(contentsOf: pendingTextFile) else { return [] }
        return (try? JSONDecoder().decode([CompanionTextCheckpoint].self, from: data)) ?? []
    }

    static func savePendingText(_ entries: [CompanionTextCheckpoint]) {
        write(entries, to: pendingTextFile)
    }

    /// Finish queued checkpoints before releasing iOS background execution time.
    static func flush() async {
        await withCheckedContinuation { continuation in
            queue.async { continuation.resume() }
        }
    }

    private static func write<T: Encodable & Sendable>(_ value: T, to file: URL) {
        queue.async {
            guard let data = try? JSONEncoder().encode(value) else { return }
            try? FileManager.default.createDirectory(at: URL.applicationSupportDirectory, withIntermediateDirectories: true)
            try? data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            UniSyncSharedContainer.applyStorageProtection(to: file)
        }
    }
}
