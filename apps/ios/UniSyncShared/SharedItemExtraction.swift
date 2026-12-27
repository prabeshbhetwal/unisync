import Foundation
#if canImport(UIKit)
import ImageIO
import UIKit
import UniformTypeIdentifiers

public enum SharedExtractionError: LocalizedError, Sendable {
    case noSupportedItems
    case invalidFileName
    case unsupportedFileType
    case providerUnavailable(String)

    public var errorDescription: String? {
        switch self {
        case .noSupportedItems:
            return "No supported text, links, images, videos, or files were found to share."
        case .invalidFileName:
            return "A shared attachment has an invalid file name."
        case .unsupportedFileType:
            return "Only regular files and folders can be shared."
        case .providerUnavailable(let detail):
            return detail
        }
    }
}

/// Apple-supported, memory-bounded attachment extractor for iOS Share Extensions.
///
/// Uses `loadFileRepresentation` + `NSFileCoordinator` for images, videos, and files so large
/// media items stream directly into the shared App Group staging directory instead of loading
/// entire payloads into the Share Extension's ~120 MB memory budget.
public enum SharedItemExtractor {
    /// What could be read from a share, and how many attachments could not.
    public struct Extraction: Sendable {
        public let items: [SharedAttachmentItem]
        public let unreadable: Int

        public var notice: String? {
            guard unreadable > 0 else { return nil }
            let total = items.count + unreadable
            return "\(items.count) of \(total) items added. "
                + (unreadable == 1 ? "One couldn’t be read." : "\(unreadable) couldn’t be read.")
        }
    }

    @MainActor
    public static func extract(
        from extensionItems: [NSExtensionItem],
        stagingFilesDirectory: URL
    ) async throws -> Extraction {
        var providers: [NSItemProvider] = []
        var fallbackTexts: [String] = []
        for item in extensionItems {
            if let attachments = item.attachments, !attachments.isEmpty {
                providers.append(contentsOf: attachments)
            } else if let text = item.attributedContentText?.string ?? item.attributedTitle?.string {
                let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty { fallbackTexts.append(trimmed) }
            }
        }

        var results: [SharedAttachmentItem] = []
        var seenTextPayloads: Set<String> = []
        var unreadable = 0
        var firstError: Error?

        for provider in providers {
            let attempt: SharedAttachmentItem?
            do {
                attempt = try await extractProvider(provider, into: stagingFilesDirectory)
            } catch {
                try Task.checkCancellation()
                // One unreadable attachment must not cost the person the others.
                unreadable += 1
                firstError = firstError ?? error
                continue
            }
            guard let extracted = attempt else {
                // Nothing usable came back, so the person has to hear that this one is missing.
                unreadable += 1
                continue
            }
            if extracted.kind == .text || extracted.kind == .url,
               let text = extracted.text?.trimmingCharacters(in: .whitespacesAndNewlines),
               !text.isEmpty {
                let key = extracted.kind.rawValue + ":" + text
                if !seenTextPayloads.insert(key).inserted { continue }
            }
            results.append(extracted)
        }

        if results.isEmpty {
            for text in fallbackTexts {
                let kind: SharedAttachmentKind = isWebURL(text) ? .url : .text
                let key = kind.rawValue + ":" + text
                guard seenTextPayloads.insert(key).inserted else { continue }
                results.append(SharedAttachmentItem(
                    kind: kind,
                    text: text,
                    byteSize: Int64(text.utf8.count),
                    advertisedFormats: [kind == .url ? UTType.url.identifier : UTType.utf8PlainText.identifier]
                ))
            }
        }

        guard !results.isEmpty else {
            throw firstError ?? SharedExtractionError.noSupportedItems
        }
        return Extraction(items: results, unreadable: unreadable)
    }

    @MainActor
    public static func extractProvider(
        _ provider: NSItemProvider,
        into filesDirectory: URL
    ) async throws -> SharedAttachmentItem? {
        let formatIDs = provider.registeredTypeIdentifiers
        let types = formatIDs.compactMap(UTType.init)

        // 1. Explicit file URLs (Files app, Documents, Mail attachments, dragged folders)
        if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
            if let url = try? await loadURL(provider, fileOnly: true), url.isFileURL {
                let suggestedName = provider.suggestedName
                let preferredType = types.first(where: { !$0.conforms(to: .fileURL) })
                return try await Task.detached(priority: .userInitiated) {
                    try stageExistingFile(
                        at: url,
                        into: filesDirectory,
                        suggestedName: suggestedName,
                        preferredType: preferredType,
                        formats: formatIDs
                    )
                }.value
            }
        }

        // 2. Videos / Movies — ALWAYS stream via loadFileRepresentation to stay inside extension RAM limits.
        if let movieType = types.first(where: { $0.conforms(to: .movie) || $0.conforms(to: .video) || $0.conforms(to: .audiovisualContent) && !$0.conforms(to: .audio) }) {
            let stagedURL = try await loadFileCopy(provider, as: movieType, into: filesDirectory)
            return try buildStagedAttachment(
                stagedURL: stagedURL,
                kind: .video,
                mimeType: movieType.preferredMIMEType ?? UTType(filenameExtension: stagedURL.pathExtension)?.preferredMIMEType ?? "video/mp4",
                formats: formatIDs,
                filesDirectory: filesDirectory
            )
        }

        // 3. Images — prefer streaming file representation; fall back to data or UIImage when Photos/screenshots vend in-memory objects.
        if let imageType = types.first(where: { $0.conforms(to: .image) }) {
            let stagedURL: URL
            if let copied = try? await loadFileCopy(provider, as: imageType, into: filesDirectory) {
                stagedURL = copied
            } else if let data = try? await loadData(provider, as: imageType.identifier), !data.isEmpty {
                let detectedType = Self.imageType(from: data) ?? imageType
                stagedURL = try writeRawImageData(
                    data,
                    type: detectedType,
                    suggestedName: provider.suggestedName,
                    into: filesDirectory
                )
            } else if let image = try? await loadUIImage(provider),
                      let pngData = image.pngData(), !pngData.isEmpty {
                stagedURL = try writeRawImageData(
                    pngData,
                    type: .png,
                    suggestedName: provider.suggestedName,
                    into: filesDirectory
                )
            } else {
                throw SharedExtractionError.providerUnavailable("The shared image could not be loaded.")
            }

            let resolvedType = Self.imageType(at: stagedURL) ?? imageType
            let mime = resolvedType.preferredMIMEType ?? "image/png"
            return try buildStagedAttachment(
                stagedURL: stagedURL,
                kind: .image,
                mimeType: mime,
                formats: formatIDs,
                filesDirectory: filesDirectory
            )
        }

        // 4. Web URLs (Safari, browsers, Maps, Notes links)
        if provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
            if let url = try? await loadURL(provider, fileOnly: false) {
                if url.isFileURL {
                    let suggestedName = provider.suggestedName
                    return try await Task.detached(priority: .userInitiated) {
                        try stageExistingFile(
                            at: url,
                            into: filesDirectory,
                            suggestedName: suggestedName,
                            preferredType: nil,
                            formats: formatIDs
                        )
                    }.value
                }
                let text = url.absoluteString
                return SharedAttachmentItem(
                    kind: .url,
                    text: text,
                    byteSize: Int64(text.utf8.count),
                    advertisedFormats: formatIDs
                )
            }
        }

        // 5. Generic files / PDFs / audio / archives / folders (non-plain-text data)
        let hasText = provider.canLoadObject(ofClass: NSString.self)
            || provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier)
            || provider.hasItemConformingToTypeIdentifier(UTType.utf8PlainText.identifier)
            || provider.hasItemConformingToTypeIdentifier(UTType.html.identifier)
            || provider.hasItemConformingToTypeIdentifier(UTType.rtf.identifier)

        let suggestedHasExtension = provider.suggestedName
            .map { !(($0.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).pathExtension.isEmpty) } ?? false

        if let fileType = types.first(where: {
            $0.conforms(to: .directory)
                || $0.conforms(to: .pdf)
                || $0.conforms(to: .audio)
                || $0.conforms(to: .archive)
                || (suggestedHasExtension && ($0.conforms(to: .data) || $0.conforms(to: .content)) && !$0.conforms(to: .url) && !$0.conforms(to: .propertyList))
                || ($0.conforms(to: .data) && !$0.conforms(to: .text) && (!$0.conforms(to: .propertyList)) && (!hasText || provider.suggestedName != nil))
                || (provider.suggestedName != nil && $0 != .plainText && $0 != .utf8PlainText
                    && $0 != .html && $0 != .rtf && $0 != .url && $0.preferredFilenameExtension != nil)
        }) {
            let stagedURL = try await loadFileCopy(provider, as: fileType, into: filesDirectory)
            let mime = fileType.preferredMIMEType
                ?? UTType(filenameExtension: stagedURL.pathExtension)?.preferredMIMEType
                ?? "application/octet-stream"
            return try buildStagedAttachment(
                stagedURL: stagedURL,
                kind: .file,
                mimeType: mime,
                formats: formatIDs,
                filesDirectory: filesDirectory
            )
        }

        // 6. Plain & Rich Text (Notes, Messages, Mail, Safari selection)
        let htmlData = provider.hasItemConformingToTypeIdentifier(UTType.html.identifier)
            ? try? await loadData(provider, as: UTType.html.identifier) : nil
        let rtfData = provider.hasItemConformingToTypeIdentifier(UTType.rtf.identifier)
            ? try? await loadData(provider, as: UTType.rtf.identifier) : nil
        let html = htmlData.flatMap { String(data: $0, encoding: .utf8) }

        var plainText: String?
        if provider.canLoadObject(ofClass: NSString.self) {
            plainText = try? await loadString(provider)
        }
        if plainText == nil, provider.hasItemConformingToTypeIdentifier(UTType.utf8PlainText.identifier) {
            plainText = (try? await loadData(provider, as: UTType.utf8PlainText.identifier))
                .flatMap { String(data: $0, encoding: .utf8) }
        }
        if plainText == nil, provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
            plainText = (try? await loadData(provider, as: UTType.plainText.identifier))
                .flatMap { String(data: $0, encoding: .utf8) }
        }
        if plainText == nil, let rtfData {
            plainText = try? NSAttributedString(
                data: rtfData,
                options: [.documentType: NSAttributedString.DocumentType.rtf],
                documentAttributes: nil
            ).string
        }
        if plainText == nil, let html {
            plainText = html.replacingOccurrences(of: "<[^>]+>", with: "", options: .regularExpression)
        }

        let resolvedText = plainText ?? ""
        guard !resolvedText.isEmpty || html != nil || rtfData != nil else { return nil }
        let kind: SharedAttachmentKind = (html == nil && rtfData == nil && isWebURL(resolvedText)) ? .url : .text
        let byteSize = Int64(max(resolvedText.utf8.count, max(html?.utf8.count ?? 0, rtfData?.count ?? 0)))
        return SharedAttachmentItem(
            kind: kind,
            text: resolvedText,
            html: html,
            rtfBase64: rtfData?.base64EncodedString(),
            byteSize: byteSize,
            advertisedFormats: formatIDs
        )
    }

    // MARK: - Staging helpers

    private static func stageExistingFile(
        at url: URL,
        into filesDirectory: URL,
        suggestedName: String?,
        preferredType: UTType?,
        formats: [String]
    ) throws -> SharedAttachmentItem {
        let copied = try copyCoordinated(
            from: url,
            into: filesDirectory,
            suggestedName: suggestedName,
            fallbackExtension: preferredType?.preferredFilenameExtension
        )
        let resourceValues = try? copied.resourceValues(forKeys: [.contentTypeKey, .isDirectoryKey])
        let contentType = resourceValues?.contentType ?? UTType(filenameExtension: copied.pathExtension) ?? preferredType
        let kind: SharedAttachmentKind
        if resourceValues?.isDirectory == true {
            kind = .file
        } else if let contentType, contentType.conforms(to: .image) {
            kind = .image
        } else if let contentType, contentType.conforms(to: .movie) || contentType.conforms(to: .video) {
            kind = .video
        } else {
            kind = .file
        }
        let mime = contentType?.preferredMIMEType ?? "application/octet-stream"
        return try buildStagedAttachment(
            stagedURL: copied,
            kind: kind,
            mimeType: mime,
            formats: formats,
            filesDirectory: filesDirectory
        )
    }

    private static func buildStagedAttachment(
        stagedURL: URL,
        kind: SharedAttachmentKind,
        mimeType: String,
        formats: [String],
        filesDirectory: URL
    ) throws -> SharedAttachmentItem {
        let size = computeFileSize(at: stagedURL)
        var thumbRelPath: String?
        if kind == .image, let thumbData = makeThumbnail(at: stagedURL) {
            let thumbName = ".thumb-\(UUID().uuidString).jpg"
            let thumbURL = filesDirectory.appending(path: thumbName)
            if (try? thumbData.write(to: thumbURL, options: .atomic)) != nil {
                thumbRelPath = "files/\(thumbName)"
            }
        }
        return SharedAttachmentItem(
            kind: kind,
            relativePath: "files/\(stagedURL.lastPathComponent)",
            thumbnailRelativePath: thumbRelPath,
            fileName: stagedURL.lastPathComponent,
            mimeType: mimeType,
            byteSize: size,
            advertisedFormats: formats
        )
    }

    private static func writeRawImageData(
        _ data: Data,
        type: UTType,
        suggestedName: String?,
        into filesDirectory: URL
    ) throws -> URL {
        try FileManager.default.createDirectory(at: filesDirectory, withIntermediateDirectories: true)
        let ext = type.preferredFilenameExtension ?? "png"
        let base = sanitizeFileName(suggestedName) ?? "Shared-Image"
        let hasExt = !(base as NSString).pathExtension.isEmpty
        let fileName = uniqueFileName(hasExt ? base : "\(base).\(ext)", in: filesDirectory)
        let target = filesDirectory.appending(path: fileName)
        try data.write(to: target, options: .atomic)
        return target
    }

    private static func copyCoordinated(
        from source: URL,
        into directory: URL,
        suggestedName: String?,
        fallbackExtension: String?
    ) throws -> URL {
        guard source.isFileURL else { throw SharedExtractionError.unsupportedFileType }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let scoped = source.startAccessingSecurityScopedResource()
        defer { if scoped { source.stopAccessingSecurityScopedResource() } }

        var coordinatorError: NSError?
        var copyResult: Result<URL, Error>?
        NSFileCoordinator().coordinate(readingItemAt: source, options: .withoutChanges, error: &coordinatorError) { readable in
            copyResult = Result {
                try copyValidatedItem(from: readable, into: directory, suggestedName: suggestedName, fallbackExtension: fallbackExtension)
            }
        }
        if let coordinatorError { throw coordinatorError }
        guard let copyResult else {
            throw SharedExtractionError.providerUnavailable("Could not read the shared file.")
        }
        return try copyResult.get()
    }

    private static func copyValidatedItem(
        from url: URL,
        into directory: URL,
        suggestedName: String?,
        fallbackExtension: String?
    ) throws -> URL {
        let attributes = try url.resourceValues(forKeys: [.isDirectoryKey, .isRegularFileKey, .isSymbolicLinkKey])
        guard attributes.isSymbolicLink != true,
              attributes.isDirectory == true || attributes.isRegularFile == true else {
            throw SharedExtractionError.unsupportedFileType
        }
        guard var name = [suggestedName, url.lastPathComponent].compactMap(sanitizeFileName).first else {
            throw SharedExtractionError.invalidFileName
        }
        if attributes.isDirectory != true,
           (name as NSString).pathExtension.isEmpty {
            let sourceExt = (url.lastPathComponent as NSString).pathExtension
            let chosenExt = !sourceExt.isEmpty ? sourceExt : (fallbackExtension ?? "")
            if !chosenExt.isEmpty {
                name += "." + chosenExt
            }
        }
        let unique = uniqueFileName(name, in: directory)
        let destination = directory.appending(path: unique)
        try FileManager.default.copyItem(at: url, to: destination)
        return destination
    }

    private static func sanitizeFileName(_ candidate: String?) -> String? {
        guard let raw = candidate?.trimmingCharacters(in: .whitespacesAndNewlines),
              !raw.isEmpty,
              raw != ".", raw != "..",
              !raw.contains("/"), !raw.contains("\\"), !raw.contains("\0"),
              !raw.dropFirst().hasPrefix(":") else {
            return nil
        }
        return raw
    }

    private static func uniqueFileName(_ name: String, in directory: URL) -> String {
        let existing = Set((try? FileManager.default.contentsOfDirectory(atPath: directory.path))?.map { $0.lowercased() } ?? [])
        let ext = (name as NSString).pathExtension
        let base = (name as NSString).deletingPathExtension
        var unique = name
        var index = 2
        while existing.contains(unique.lowercased()) {
            unique = "\(base) (\(index))" + (ext.isEmpty ? "" : ".\(ext)")
            index += 1
        }
        return unique
    }

    private static func computeFileSize(at url: URL) -> Int64 {
        let manager = FileManager.default
        let values = try? url.resourceValues(forKeys: [.isDirectoryKey, .fileSizeKey])
        if values?.isDirectory != true {
            return Int64(values?.fileSize ?? 0)
        }
        var total: Int64 = 0
        if let enumerator = manager.enumerator(at: url, includingPropertiesForKeys: [.isRegularFileKey, .fileSizeKey]) {
            for case let fileURL as URL in enumerator {
                if let fileValues = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
                   fileValues.isRegularFile == true {
                    total += Int64(fileValues.fileSize ?? 0)
                }
            }
        }
        return total
    }

    private static func isWebURL(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.contains(where: \.isWhitespace),
              let url = URL(string: trimmed),
              let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https" else {
            return false
        }
        return url.host != nil
    }

    private static func imageType(from bytes: Data) -> UTType? {
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              let identifier = CGImageSourceGetType(source) else { return nil }
        return UTType(identifier as String)
    }

    private static func imageType(at url: URL) -> UTType? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let identifier = CGImageSourceGetType(source) else { return nil }
        return UTType(identifier as String)
    }

    private static func makeThumbnail(at url: URL) -> Data? {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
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
    }

    // MARK: - NSItemProvider async adapters

    @MainActor
    private static func loadData(_ provider: NSItemProvider, as identifier: String) async throws -> Data {
        try await withCheckedThrowingContinuation { continuation in
            provider.loadDataRepresentation(forTypeIdentifier: identifier) { bytes, error in
                if let bytes {
                    continuation.resume(returning: bytes)
                } else {
                    continuation.resume(throwing: error ?? SharedExtractionError.providerUnavailable("The shared data is unavailable."))
                }
            }
        }
    }

    @MainActor
    private static func loadURL(_ provider: NSItemProvider, fileOnly: Bool) async throws -> URL {
        let typeID = fileOnly ? UTType.fileURL.identifier : UTType.url.identifier
        if provider.canLoadObject(ofClass: NSURL.self) {
            if let url = try? await withCheckedThrowingContinuation({ (continuation: CheckedContinuation<URL, Error>) in
                provider.loadObject(ofClass: NSURL.self) { object, error in
                    if let url = object as? URL {
                        continuation.resume(returning: url)
                    } else {
                        continuation.resume(throwing: error ?? SharedExtractionError.providerUnavailable("The shared URL is unavailable."))
                    }
                }
            }) {
                if !fileOnly || url.isFileURL { return url }
            }
        }
        return try await withCheckedThrowingContinuation { continuation in
            provider.loadItem(forTypeIdentifier: typeID, options: nil) { item, error in
                if let url = item as? URL {
                    continuation.resume(returning: url)
                } else if let data = item as? Data, let url = URL(dataRepresentation: data, relativeTo: nil) {
                    continuation.resume(returning: url)
                } else if let str = item as? String, let url = URL(string: str) {
                    continuation.resume(returning: url)
                } else {
                    continuation.resume(throwing: error ?? SharedExtractionError.providerUnavailable("The shared URL is unavailable."))
                }
            }
        }
    }

    @MainActor
    private static func loadString(_ provider: NSItemProvider) async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            provider.loadObject(ofClass: NSString.self) { object, error in
                if let text = object as? String {
                    continuation.resume(returning: text)
                } else {
                    continuation.resume(throwing: error ?? SharedExtractionError.providerUnavailable("The shared text is unavailable."))
                }
            }
        }
    }

    @MainActor
    private static func loadUIImage(_ provider: NSItemProvider) async throws -> UIImage {
        try await withCheckedThrowingContinuation { continuation in
            provider.loadObject(ofClass: UIImage.self) { object, error in
                if let image = object as? UIImage {
                    continuation.resume(returning: image)
                } else {
                    continuation.resume(throwing: error ?? SharedExtractionError.providerUnavailable("The shared image is unavailable."))
                }
            }
        }
    }

    @MainActor
    private static func loadFileCopy(_ provider: NSItemProvider, as type: UTType, into directory: URL) async throws -> URL {
        let name = provider.suggestedName
        let ext = type.preferredFilenameExtension
        return try await withCheckedThrowingContinuation { continuation in
            provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
                guard let url else {
                    continuation.resume(throwing: error ?? SharedExtractionError.providerUnavailable("The shared file is unavailable."))
                    return
                }
                // Copy before returning because the system cleans up the temporary provider URL after this callback.
                continuation.resume(with: Result {
                    try copyCoordinated(from: url, into: directory, suggestedName: name, fallbackExtension: ext)
                })
            }
        }
    }
}
#endif
