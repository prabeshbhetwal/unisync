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
        let capturedItemIDs: [UUID]
        let hasBinaryAttachments: Bool
        let tickets: [UUID: UUID]
        var allCaptured = true

        @MainActor func applyDescription(_ description: String?) async throws {
            guard let description, !description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
            guard !capturedItemIDs.isEmpty else { throw SharedBridgeError(message: "No new capture for this description.") }
            let draft = MultiTeamShareState(clipboardDescription: description)
            for id in capturedItemIDs {
                guard let ticket = tickets[id] else { throw SharedBridgeError(message: "Capture ticket unavailable.") }
                try await draft.saveDescription(id: id, ticket: ticket)
            }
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

    /// Captures all attachments in `entry` into the running `UniSyncEngine`'s clipboard history.
    /// Caller MUST already hold `DataDirOwnerLock` and have started `UniSyncIOSBridge`.
    static func captureClipboardEntry(
        _ entry: SharedQueueEntry,
        profileDirectory: URL,
        bridge: UniSyncIOSBridge = .shared
    ) throws -> CaptureBatchResult {
        let importsRoot = profileDirectory.appending(path: "clipboard-imports", directoryHint: .isDirectory)
        let stagingDir = importsRoot.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        var createdStaging = false
        var stagedFiles: [URL] = []
        var fileFormats: [String] = []
        var hasBinaryAttachments = false
        var capturedItemIDs: [UUID] = []
        var tickets: [UUID: UUID] = [:]

        var allCaptured = true
        func remember(_ captured: NativeCapture) {
            guard let id = captured.id, captured.suppressed != true else { allCaptured = false; return }
            capturedItemIDs.append(id)
            tickets[id] = captured.capture_ticket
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
                guard !text.isEmpty || item.html != nil || rtf != nil else { allCaptured = false; continue }
                let input = NativeTextInput(
                    text: text,
                    html: item.html,
                    rtf: rtf,
                    formats: item.advertisedFormats
                )
                let captured: NativeCapture = try decode(bridge.capture(input))
                remember(captured)

            case .image:
                hasBinaryAttachments = true
                guard let rel = item.relativePath,
                      let fileURL = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: rel) else {
                    throw SharedBridgeError(message: "Shared image file is missing from the queue.")
                }
                let attrs = try FileManager.default.attributesOfItem(atPath: fileURL.path)
                let size = (attrs[.size] as? NSNumber)?.int64Value ?? item.byteSize
                if size > 0 && size <= maxInMemoryImageBytes {
                    let bytes = try Data(contentsOf: fileURL, options: .mappedIfSafe)
                    let thumb: Data?
                    if let thumbRel = item.thumbnailRelativePath,
                       let thumbURL = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: thumbRel) {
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
                    remember(captured)
                } else {
                    try ensureStaging()
                    let copied = try copyIntoStaging(fileURL, destinationDir: stagingDir)
                    stagedFiles.append(copied)
                    fileFormats.append(contentsOf: item.advertisedFormats)
                }

            case .video, .file:
                hasBinaryAttachments = true
                guard let rel = item.relativePath,
                      let fileURL = SharedImportQueue.resolveFileURL(entryID: entry.id, relativePath: rel) else {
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
            remember(captured)
        }

        let batch = CaptureBatchResult(capturedItemIDs: capturedItemIDs, hasBinaryAttachments: hasBinaryAttachments, tickets: tickets, allCaptured: allCaptured)
        let cleanTags = entry.tags
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        if !cleanTags.isEmpty {
            for itemID in capturedItemIDs {
                if let ticket = tickets[itemID] {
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
