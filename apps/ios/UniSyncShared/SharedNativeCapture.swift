import Foundation

#if canImport(UIKit)
import ImageIO
import UniformTypeIdentifiers
#endif

public struct SharedBridgeError: LocalizedError, Sendable {
    public let message: String
    public var errorDescription: String? { message }
    public init(message: String) { self.message = message }
}

/// Shared native capture & delivery helper used by BOTH the main app (`UniSyncStore`)
/// and the Share Extension (`ShareViewController`) under the exclusive `DataDirOwnerLock`.
enum SharedNativeCapture {
    /// Keep raw in-memory image captures bounded so Share Extensions stay well below iOS's ~120 MB jetsam limit.
    private static let maxInMemoryImageBytes: Int64 = 16 * 1024 * 1024

    static func decode<T: Decodable & Sendable>(_ json: String) throws -> T {
        let result = try JSONDecoder().decode(NativeResult<T>.self, from: Data(json.utf8))
        guard result.ok, let value = result.data else {
            throw SharedBridgeError(message: result.error ?? "Unexpected native response")
        }
        return value
    }

    static func decodeStatus(_ json: String) -> NativeStatus? {
        try? decode(json)
    }

    struct CaptureBatchResult: Sendable {
        private(set) var capturedItemIDs: [UUID] = []
        private(set) var tickets: [UUID: UUID] = [:]
        var hasBinaryAttachments = false
        private var skipped = false
        var allCaptured: Bool { !skipped && !capturedItemIDs.isEmpty }

        mutating func record(_ captured: NativeCapture?) {
            guard let captured, let id = captured.id, captured.suppressed != true else {
                skipped = true
                return
            }
            capturedItemIDs.append(id)
            tickets[id] = captured.capture_ticket
        }

        var skippedNotice: String? {
            if capturedItemIDs.isEmpty { return "No items were added to history." }
            return allCaptured ? nil : "Only some items were added to history."
        }

        func confirmedDevices(
            among remotePeerIDs: Set<String>, acknowledgements: (UUID) -> [String]?
        ) -> Set<String>? {
            guard allCaptured else { return [] }
            var acknowledged = remotePeerIDs
            for itemID in capturedItemIDs {
                guard let ids = acknowledgements(itemID) else { return nil }
                acknowledged.formIntersection(ids)
                if acknowledged.isEmpty { break }
            }
            return acknowledged
        }

        @MainActor func finishImport(description: String?) async -> (title: String, detail: String)? {
            if !capturedItemIDs.isEmpty, let description,
               !description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                let draft = MultiTeamShareState(clipboardDescription: description)
                do {
                    for id in capturedItemIDs {
                        guard let ticket = tickets[id] else { throw SharedBridgeError(message: "Capture ticket unavailable.") }
                        try await draft.saveDescription(id: id, ticket: ticket)
                    }
                } catch {
                    return (skippedNotice ?? "Saved to history.", "Couldn’t save the description. " + error.localizedDescription)
                }
            }
            guard let skippedNotice else { return nil }
            return (skippedNotice, "UniSync can skip protected, duplicate or empty items.")
        }

        func deliveryStatus(_ id: UUID, bridge: UniSyncIOSBridge) -> String {
            guard let ticket = tickets[id] else { return bridge.clipboardDeliveryStatus(id) }
            return request("share.delivery", id: id, ticket: ticket, bridge: bridge)
        }

        func request(_ operation: String, id: UUID, ticket: UUID, tags: [String] = [], bridge: UniSyncIOSBridge) -> String {
            let args: [String: Any] = ["item_id": id.uuidString, "ticket": ticket.uuidString, "tags": tags]
            guard let data = try? JSONSerialization.data(withJSONObject: args) else { return "{}" }
            return bridge.workspace(operation, String(decoding: data, as: UTF8.self))
        }
    }

    /// Captures attachments and retires processed queue items, including skipped content.
    /// Caller MUST already hold `DataDirOwnerLock` and have started `UniSyncIOSBridge`.
    static func captureClipboardEntry(
        _ entry: SharedQueueEntry,
        profileDirectory: URL,
        bridge: UniSyncIOSBridge = .shared,
        overrideRoot: URL? = nil
    ) throws -> CaptureBatchResult {
        let importsRoot = profileDirectory.appending(path: "clipboard-imports", directoryHint: .isDirectory)
        let stagingDir = importsRoot.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        var createdStaging = false
        var stagedFiles: [URL] = []
        var fileFormats: [String] = []
        var batch = CaptureBatchResult()

        func remember(_ captured: NativeCapture?, item: SharedAttachmentItem? = nil) throws {
            batch.record(captured)
            if entry.status == .importing {
                try SharedImportQueue.finishClipboardItem(item, claim: entry, overrideRoot: overrideRoot)
            }
        }

        defer {
            if createdStaging {
                bridge.cleanupClipboardImports()
            }
        }

        func ensureStaging() throws {
            if !createdStaging {
                try FileManager.default.createDirectory(at: stagingDir, withIntermediateDirectories: true)
                var excluded = importsRoot
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                try? excluded.setResourceValues(values)
                createdStaging = true
            }
        }

        for item in entry.items {
            switch item.kind {
            case .text, .url:
                let text = item.text ?? ""
                let rtf = item.rtfBase64.flatMap { Data(base64Encoded: $0) }
                guard !text.isEmpty || item.html != nil || rtf != nil else {
                    try remember(nil, item: item)
                    continue
                }
                let input = NativeTextInput(
                    text: text,
                    html: item.html,
                    rtf: rtf,
                    formats: item.advertisedFormats
                )
                let captured: NativeCapture = try decode(bridge.capture(input))
                try remember(captured, item: item)

            case .image:
                batch.hasBinaryAttachments = true
                guard let rel = item.relativePath,
                      let fileURL = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: rel, overrideRoot: overrideRoot) else {
                    throw SharedBridgeError(message: "Shared image file is missing from the queue.")
                }
                let attrs = try FileManager.default.attributesOfItem(atPath: fileURL.path)
                let size = (attrs[.size] as? NSNumber)?.int64Value ?? item.byteSize
                if size > 0 && size <= maxInMemoryImageBytes {
                    let bytes = try Data(contentsOf: fileURL, options: .mappedIfSafe)
                    let thumb: Data?
                    if let thumbRel = item.thumbnailRelativePath,
                       let thumbURL = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: thumbRel, overrideRoot: overrideRoot) {
                        thumb = try? Data(contentsOf: thumbURL)
                    } else {
                        thumb = makeThumbnail(from: bytes)
                    }
                    let mime = item.mimeType ?? "image/png"
                    let metadata = NativeImageInput(
                        mime_type: mime,
                        thumbnail: thumb,
                        formats: item.advertisedFormats
                    )
                    let captured: NativeCapture = try decode(bridge.capture(image: bytes, metadata: metadata))
                    try remember(captured, item: item)
                } else {
                    try ensureStaging()
                    let copied = try copyIntoStaging(fileURL, destinationDir: stagingDir)
                    stagedFiles.append(copied)
                    fileFormats.append(contentsOf: item.advertisedFormats)
                }

            case .video, .file:
                batch.hasBinaryAttachments = true
                guard let rel = item.relativePath,
                      let fileURL = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: rel, overrideRoot: overrideRoot) else {
                    throw SharedBridgeError(message: "Shared attachment file is missing from the queue.")
                }
                try ensureStaging()
                let copied = try copyIntoStaging(fileURL, destinationDir: stagingDir)
                stagedFiles.append(copied)
                fileFormats.append(contentsOf: item.advertisedFormats)
            }
        }

        if !stagedFiles.isEmpty {
            let captured: NativeCapture = try decode(
                bridge.capture(files: NativeFilesInput(paths: stagedFiles.map(\.path), formats: fileFormats))
            )
            try remember(captured)
        }
        if entry.status == .importing, entry.items.isEmpty {
            SharedImportQueue.markCompleted(id: entry.id, overrideRoot: overrideRoot)
        }

        let cleanTags = entry.tags
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        if !cleanTags.isEmpty {
            for itemID in batch.capturedItemIDs {
                if let ticket = batch.tickets[itemID] {
                    _ = batch.request("share.tag", id: itemID, ticket: ticket, tags: cleanTags, bridge: bridge)
                } else {
                    _ = bridge.setTags(itemID, tags: cleanTags)
                }
            }
        }

        return batch
    }

    /// Resolves all staged attachment file URLs for a `.directTransfer` queue entry.
    static func resolveDirectTransferFiles(for entry: SharedQueueEntry, overrideRoot: URL? = nil) throws -> [URL] {
        guard entry.destination == .directTransfer, !entry.items.isEmpty else {
            throw SharedBridgeError(message: "No staged files are available to send.")
        }
        let paths = try UniSyncSharedContainer.ensureSharedPaths(overrideRoot: overrideRoot)
        let root = paths.entries.resolvingSymlinksInPath().standardizedFileURL
            .appending(path: entry.id.uuidString, directoryHint: .isDirectory)
            .appending(path: "files", directoryHint: .isDirectory)
        return try entry.items.map { item in
            guard let relative = item.relativePath,
                  let url = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: relative, overrideRoot: overrideRoot),
                  relative == "files/\(url.lastPathComponent)",
                  url.resolvingSymlinksInPath().standardizedFileURL.path == root.appending(path: url.lastPathComponent).path,
                  FileManager.default.isReadableFile(atPath: url.path) else {
                throw SharedBridgeError(message: "A queued file is missing or unreadable. No files were sent.")
            }
            return url
        }
    }

    private static func copyIntoStaging(_ source: URL, destinationDir: URL) throws -> URL {
        let manager = FileManager.default
        let existing = Set((try? manager.contentsOfDirectory(atPath: destinationDir.path))?.map { $0.lowercased() } ?? [])
        let name = source.lastPathComponent
        let ext = (name as NSString).pathExtension
        let base = (name as NSString).deletingPathExtension
        var unique = name
        var index = 2
        while existing.contains(unique.lowercased()) {
            unique = "\(base) (\(index))" + (ext.isEmpty ? "" : ".\(ext)")
            index += 1
        }
        let target = destinationDir.appending(path: unique)
        try manager.copyItem(at: source, to: target)
        return target
    }

    private static func makeThumbnail(from bytes: Data) -> Data? {
        #if canImport(UIKit)
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
                  kCGImageSourceCreateThumbnailFromImageAlways: true,
                  kCGImageSourceCreateThumbnailWithTransform: true,
                  kCGImageSourceThumbnailMaxPixelSize: 180,
              ] as CFDictionary) else { return nil }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out, UTType.jpeg.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(dest, image, [kCGImageDestinationLossyCompressionQuality: 0.72] as CFDictionary)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return out as Data
        #else
        return nil
        #endif
    }
}
