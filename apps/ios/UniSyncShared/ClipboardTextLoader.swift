#if canImport(UIKit)
import Foundation
import UniformTypeIdentifiers

/// What people read when the clipboard has nothing UniSync can keep.
public enum ClipboardReadError: LocalizedError, Sendable {
    case empty
    case unsupported
    case unreadable
    case spaceChanged

    public var errorDescription: String? {
        switch self {
        case .empty: "The clipboard is empty. Copy something, then tap Paste."
        case .unsupported: "UniSync can’t paste this kind of content yet. Try text, a link, an image or a file."
        case .unreadable: "UniSync couldn’t read the clipboard. Copy the item again, then tap Paste."
        case .spaceChanged: "The space changed, so nothing was saved. Try again in this space."
        }
    }
}

/// Reads links and text from a paste. Apps describe both in several ways, so each step falls back to the next.
@MainActor
public enum ClipboardTextLoader {
    /// The time all steps have together, so an app that never answers cannot hold up a paste.
    public static let timeLimit = Duration.seconds(15)

    public static func url(from provider: NSItemProvider, within limit: Duration = timeLimit) async -> URL? {
        let deadline = ContinuousClock.now + limit
        if provider.canLoadObject(ofClass: NSURL.self), let url = await url(object: provider, by: deadline) {
            return url
        }
        for type in types(of: provider, conformingTo: .url) {
            if let url = await data(type, from: provider, by: deadline, decode: decodeURL) { return url }
            if let url = await item(type, from: provider, by: deadline, decode: decodeItemURL) { return url }
        }
        return nil
    }

    public static func text(from provider: NSItemProvider, within limit: Duration = timeLimit) async -> String? {
        let deadline = ContinuousClock.now + limit
        if provider.canLoadObject(ofClass: NSString.self),
           let text = await text(object: provider, by: deadline), !text.isEmpty {
            return text
        }
        for type in types(of: provider, conformingTo: .plainText) {
            if let text = await data(type, from: provider, by: deadline, decode: { decodeText($0, type: type) }) { return text }
            if let text = await item(type, from: provider, by: deadline, decode: { decodeItemText($0, type: type) }) { return text }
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

    // Decoding happens in the provider’s own callback, which keeps a large paste off the main thread.

    private static func url(object provider: NSItemProvider, by deadline: ContinuousClock.Instant) async -> URL? {
        await ProviderReply.wait(until: deadline) { reply in
            provider.loadObject(ofClass: NSURL.self) { object, _ in reply.send(object as? URL) }
        }
    }

    private static func text(object provider: NSItemProvider, by deadline: ContinuousClock.Instant) async -> String? {
        await ProviderReply.wait(until: deadline) { reply in
            provider.loadObject(ofClass: NSString.self) { object, _ in reply.send(object as? String) }
        }
    }

    private static func data<Value: Sendable>(
        _ type: String, from provider: NSItemProvider, by deadline: ContinuousClock.Instant,
        decode: @escaping @Sendable (Data) -> Value?
    ) async -> Value? {
        await ProviderReply.wait(until: deadline) { reply in
            provider.loadDataRepresentation(forTypeIdentifier: type) { data, _ in reply.send(data.flatMap(decode)) }
        }
    }

    private static func item<Value: Sendable>(
        _ type: String, from provider: NSItemProvider, by deadline: ContinuousClock.Instant,
        decode: @escaping @Sendable (LoadedItem) -> Value?
    ) async -> Value? {
        await ProviderReply.wait(until: deadline) { reply in
            provider.loadItem(forTypeIdentifier: type, options: nil) { item, _ in
                let loaded: LoadedItem? = switch item {
                case let url as URL: .url(url)
                case let text as String: .text(text)
                case let text as NSAttributedString: .text(text.string)
                case let data as Data: .data(data)
                default: nil
                }
                reply.send(loaded.flatMap(decode))
            }
            return nil
        }
    }
}
#endif
