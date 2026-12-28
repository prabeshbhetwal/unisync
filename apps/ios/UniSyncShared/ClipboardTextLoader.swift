#if canImport(UIKit)
import Foundation
import UniformTypeIdentifiers

/// What people read when the clipboard has nothing UniSync can keep.
public enum ClipboardReadError: LocalizedError, Sendable {
    case empty
    case unsupported
    case unreadable

    public var errorDescription: String? {
        switch self {
        case .empty: "The clipboard is empty. Copy something, then tap Paste."
        case .unsupported: "UniSync can’t paste this kind of content yet. Try text, a link, an image or a file."
        case .unreadable: "UniSync couldn’t read the clipboard. Copy the item again, then tap Paste."
        }
    }
}

/// Reads links and text from a paste. Apps describe both in several ways, so each step falls back to the next.
@MainActor
public enum ClipboardTextLoader {
    public static func url(from provider: NSItemProvider) async -> URL? {
        if provider.canLoadObject(ofClass: NSURL.self), let url = await object(NSURL.self, from: provider) as? URL {
            return url
        }
        for type in types(of: provider, conformingTo: .url) {
            if let data = await data(type, from: provider) {
                if let url = decodeURL(data) { return url }
            }
            if let url = await item(type, from: provider).flatMap(decodeItemURL) { return url }
        }
        return nil
    }

    public static func text(from provider: NSItemProvider) async -> String? {
        if provider.canLoadObject(ofClass: NSString.self),
           let text = await object(NSString.self, from: provider) as? String, !text.isEmpty {
            return text
        }
        for type in types(of: provider, conformingTo: .plainText) {
            if let text = await data(type, from: provider).flatMap({ decodeText($0, type: type) }) { return text }
            if let text = await item(type, from: provider).flatMap({ decodeItemText($0, type: type) }) { return text }
        }
        return nil
    }

    private static func types(of provider: NSItemProvider, conformingTo parent: UTType) -> [String] {
        provider.registeredTypeIdentifiers.filter { UTType($0)?.conforms(to: parent) == true }
    }

    /// Some apps store a link as an archived property list or as text instead of URL bytes.
    private nonisolated static func decodeURL(_ data: Data) -> URL? {
        if let values = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [Any],
           let text = values.first as? String {
            return webURL(text)
        }
        return String(data: data, encoding: .utf8).flatMap(webURL)
    }

    private nonisolated static func decodeItemURL(_ item: LoadedItem) -> URL? {
        switch item {
        case .url(let url): url
        case .text(let text): webURL(text)
        case .data(let data): decodeURL(data)
        }
    }

    private nonisolated static func webURL(_ text: String) -> URL? {
        guard let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)), url.scheme != nil else { return nil }
        return url
    }

    private nonisolated static func decodeText(_ data: Data, type: String) -> String? {
        let utf16 = type == UTType.utf16PlainText.identifier || type == UTType.utf16ExternalPlainText.identifier
        let text = utf16 ? String(data: data, encoding: .utf16) : String(data: data, encoding: .utf8)
        return text?.isEmpty == false ? text : nil
    }

    private nonisolated static func decodeItemText(_ item: LoadedItem, type: String) -> String? {
        switch item {
        case .text(let text): text.isEmpty ? nil : text
        case .data(let data): decodeText(data, type: type)
        case .url(let url): url.isFileURL ? nil : url.absoluteString
        }
    }

    private enum LoadedItem: Sendable {
        case url(URL), text(String), data(Data)
    }

    private static func object(_ type: any NSItemProviderReading.Type, from provider: NSItemProvider) async -> (any Sendable)? {
        await withCheckedContinuation { continuation in
            provider.loadObject(ofClass: type) { object, _ in
                if let url = object as? URL { continuation.resume(returning: url) }
                else { continuation.resume(returning: object as? String) }
            }
        }
    }

    private static func data(_ type: String, from provider: NSItemProvider) async -> Data? {
        await withCheckedContinuation { continuation in
            provider.loadDataRepresentation(forTypeIdentifier: type) { data, _ in continuation.resume(returning: data) }
        }
    }

    private static func item(_ type: String, from provider: NSItemProvider) async -> LoadedItem? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: type, options: nil) { item, _ in
                let loaded: LoadedItem? = switch item {
                case let url as URL: .url(url)
                case let text as String: .text(text)
                case let text as NSAttributedString: .text(text.string)
                case let data as Data: .data(data)
                default: nil
                }
                continuation.resume(returning: loaded)
            }
        }
    }
}
#endif
