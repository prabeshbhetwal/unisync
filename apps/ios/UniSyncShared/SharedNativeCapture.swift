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

enum ShareOutcomeKind: Equatable, Sendable {
    case delivered(title: String, detail: String)
    case queued(title: String, detail: String)
    case teamResult(String)
}

protocol ClipboardCaptureBridge {
    func status() -> String
    func refreshConnectivity() -> String
    func clipboardDeliveryStatus(_ id: UUID) -> String
    func capture(_ text: NativeTextInput) -> String
    func capture(image: Data, metadata: NativeImageInput) -> String
    func capture(files: NativeFilesInput) -> String
    func cleanupClipboardImports()
    func workspace(_ operation: String, _ arguments: String) -> String
    func setTags(_ id: UUID, tags: [String]) -> String
}

extension UniSyncIOSBridge: ClipboardCaptureBridge {}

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
        var metadataIncomplete = false
        var allCaptured: Bool { !skipped && !capturedItemIDs.isEmpty }

        @discardableResult mutating func record(_ captured: NativeCapture?) -> UUID? {
            guard let captured, let id = captured.id, captured.suppressed != true else {
                skipped = true
                return nil
            }
            capturedItemIDs.append(id)
            tickets[id] = captured.capture_ticket
            return id
        }

        var skippedNotice: String? {
            if capturedItemIDs.isEmpty { return "No items were added to history." }
            return allCaptured ? nil : "Only some items were added to history."
        }

        var notice: (title: String, detail: String)? {
            if metadataIncomplete {
                return (skippedNotice ?? "Saved to history.", "Some tags or descriptions couldn’t be saved.")
            }
            guard let skippedNotice else { return nil }
            return (skippedNotice, "UniSync can skip protected, duplicate or empty items.")
        }

        func confirmDelivery(
            among peers: Set<String>, until deadline: ContinuousClock.Instant,
            refresh: () -> Void, acknowledgements: (UUID) -> [String]?
        ) async -> Set<String> {
            guard !capturedItemIDs.isEmpty, !peers.isEmpty, !Task.isCancelled, ContinuousClock.now < deadline else { return [] }
            refresh()
            while ContinuousClock.now < deadline && !Task.isCancelled {
                var confirmed = peers
                for id in capturedItemIDs {
                    guard !Task.isCancelled, ContinuousClock.now < deadline, let ids = acknowledgements(id) else { return [] }
                    confirmed.formIntersection(ids)
                    if confirmed.isEmpty { break }
                }
                // Give saved items the same delivery window without confirming a partial share.
                if !confirmed.isEmpty { return notice == nil ? confirmed : [] }
                try? await Task.sleep(until: min(deadline, ContinuousClock.now + .milliseconds(300)), clock: .continuous)
            }
            return []
        }

        func deliveryStatus(_ id: UUID, bridge: any ClipboardCaptureBridge) -> String {
            guard let ticket = tickets[id] else { return bridge.clipboardDeliveryStatus(id) }
            return request("share.delivery", ["item_id": id.uuidString, "ticket": ticket.uuidString], bridge: bridge)
        }

        func request(_ operation: String, _ args: [String: Any], bridge: any ClipboardCaptureBridge) -> String {
            guard let data = try? JSONSerialization.data(withJSONObject: args) else { return "{}" }
            return bridge.workspace(operation, String(decoding: data, as: UTF8.self))
        }
    }

    /// Captures attachments and retires processed queue items, including skipped content.
    /// Caller MUST already hold `DataDirOwnerLock` and have started `UniSyncIOSBridge`.
    static func captureClipboardEntry(
        _ entry: SharedQueueEntry,
        profileDirectory: URL,
        bridge: any ClipboardCaptureBridge = UniSyncIOSBridge.shared,
        overrideRoot: URL? = nil
    ) throws -> CaptureBatchResult {
        let importsRoot = profileDirectory.appending(path: "clipboard-imports", directoryHint: .isDirectory)
        let stagingDir = importsRoot.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        var createdStaging = false
        var stagedFiles: [URL] = []
        var fileFormats: [String] = []
        var batch = CaptureBatchResult()
        let tags = entry.tags.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let draft = MultiTeamShareState(clipboardDescription: entry.clipboardDescription ?? "")

        func remember(_ captured: NativeCapture?, item: SharedAttachmentItem? = nil) throws {
            // A capture ticket belongs to this engine. Finish its metadata before retiring the item.
            if let id = batch.record(captured) {
                let ticket = batch.tickets[id]
                if !tags.isEmpty {
                    let reply = ticket.map {
                        batch.request("share.tag", ["item_id": id.uuidString, "ticket": $0.uuidString, "tags": tags], bridge: bridge)
                    } ?? bridge.setTags(id, tags: tags)
                    let result: NativeUpdatedResult? = try? decode(reply)
                    if result?.updated != true { batch.metadataIncomplete = true }
                }
                if !draft.trimmedDescription.isEmpty {
                    let result: NativeUpdatedResult? = ticket.flatMap {
                        try? decode(batch.request("share.setMetadata", draft.metadataArguments(id: id, ticket: $0), bridge: bridge))
                    }
                    if result?.updated != true { batch.metadataIncomplete = true }
                }
            }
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

        return batch
    }

    /// The extension already holds the initialized profile lock and has started the engine.
    static func deliverClipboardEntry(
        id: UUID, profileDirectory: URL, bridge: any ClipboardCaptureBridge,
        deadline: ContinuousClock.Instant, overrideRoot: URL? = nil
    ) async -> ShareOutcomeKind {
        guard !Task.isCancelled, ContinuousClock.now < deadline,
              let claimed = SharedImportQueue.claimEntry(id: id, overrideRoot: overrideRoot) else {
            return .queued(
                title: "Queued for UniSync",
                detail: "Open UniSync to see which items were added to history."
            )
        }

        let captureResult: CaptureBatchResult
        do {
            try Task.checkCancellation()
            captureResult = try captureClipboardEntry(
                claimed, profileDirectory: profileDirectory, bridge: bridge, overrideRoot: overrideRoot
            )
        } catch {
            SharedImportQueue.requeueInterrupted(id: claimed.id, overrideRoot: overrideRoot)
            return .queued(
                title: "Import interrupted",
                detail: "Open UniSync to check history and retry any remaining items."
            )
        }

        let unconfirmed = captureResult.notice.map { ShareOutcomeKind.queued(title: $0.title, detail: $0.detail) } ?? .queued(
            title: "Saved to history",
            detail: "Delivery could not be confirmed. Open UniSync to check sync status."
        )
        guard !captureResult.capturedItemIDs.isEmpty, !Task.isCancelled, ContinuousClock.now < deadline,
              let initialStatus = decodeStatus(bridge.status()) else { return unconfirmed }
        let remotePeers = initialStatus.peers.filter { !$0.is_self }
        if remotePeers.isEmpty {
            if captureResult.notice != nil { return unconfirmed }
            return .queued(
                title: "Saved to history · Waiting for a device",
                detail: "Saved to UniSync on this device. Pair a device in UniSync to sync it."
            )
        }

        let acknowledgedDeviceIDs = await captureResult.confirmDelivery(
            among: Set(remotePeers.map(\.device_id)), until: deadline,
            refresh: { _ = bridge.refreshConnectivity() }
        ) { itemID in
            let status: NativeClipboardDeliveryStatus? = try? decode(
                captureResult.deliveryStatus(itemID, bridge: bridge)
            )
            return status?.acknowledged_device_ids
        }
        guard !acknowledgedDeviceIDs.isEmpty else { return unconfirmed }
        var peerNamesByID: [String: String] = Dictionary(
            remotePeers.map { ($0.device_id, $0.device_name) }, uniquingKeysWith: { _, latest in latest })
        if let refreshed = decodeStatus(bridge.status()) {
            for peer in refreshed.peers where !peer.is_self {
                peerNamesByID[peer.device_id] = peer.device_name
            }
        }

        let names = acknowledgedDeviceIDs
            .map { peerNamesByID[$0] ?? String($0.prefix(8)) }
            .sorted()
            .joined(separator: ", ")
        if captureResult.hasBinaryAttachments {
            return .delivered(
                title: "Shared to \(names)",
                detail: "Large attachments download on demand while UniSync is open."
            )
        }
        return .delivered(
            title: "Shared to \(names)",
            detail: "Delivery confirmed for every item."
        )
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
