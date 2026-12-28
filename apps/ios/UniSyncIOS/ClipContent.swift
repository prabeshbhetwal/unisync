import ImageIO
import SwiftUI
import UIKit

/// A small picture of an image clip, decoded away from the main thread and kept for the next redraw.
struct ClipThumbnail<Placeholder: View>: View {
    let id: UUID
    let data: Data
    let maxPixelSize: CGFloat
    @ViewBuilder let placeholder: () -> Placeholder

    @State private var image: UIImage?

    private var key: String { "\(id.uuidString)-\(data.count)-\(Int(maxPixelSize))" }

    var body: some View {
        Group {
            if let image = image ?? ClipThumbnailCache.image(for: key) {
                // Filling its own space, so a wide picture cannot stretch the card around it.
                Color.clear.overlay { Image(uiImage: image).resizable().scaledToFill() }.clipped()
            } else {
                placeholder()
            }
        }
        .task(id: key) { image = await ClipThumbnailCache.load(data, key: key, maxPixelSize: maxPixelSize) }
    }
}

@MainActor
private enum ClipThumbnailCache {
    private static let cache: NSCache<NSString, UIImage> = {
        let cache = NSCache<NSString, UIImage>()
        cache.totalCostLimit = 48 * 1024 * 1024
        return cache
    }()

    static func image(for key: String) -> UIImage? { cache.object(forKey: key as NSString) }

    static func load(_ data: Data, key: String, maxPixelSize: CGFloat) async -> UIImage? {
        if let known = image(for: key) { return known }
        guard let decoded = await decode(data, maxPixelSize: maxPixelSize), !Task.isCancelled else { return nil }
        cache.setObject(decoded, forKey: key as NSString,
                        cost: Int(decoded.size.width * decoded.size.height * decoded.scale * decoded.scale) * 4)
        return decoded
    }

    private nonisolated static func decode(_ data: Data, maxPixelSize: CGFloat) async -> UIImage? {
        await NativeCalls.run {
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: maxPixelSize
            ]
            guard let source = CGImageSourceCreateWithData(data as CFData, nil),
                  let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
            return UIImage(cgImage: image)
        }
    }
}

/// Formatted JSON, worked out once per text instead of on every redraw of a row.
@MainActor
enum ClipJSON {
    final class Parsed {
        let pretty: String
        let summary: String
        init(pretty: String, summary: String) { self.pretty = pretty; self.summary = summary }
    }

    private static let cache: NSCache<NSString, Parsed> = {
        let cache = NSCache<NSString, Parsed>()
        cache.countLimit = 100
        return cache
    }()

    static func parsed(_ item: PasteItem) -> Parsed? {
        guard let first = item.text.first(where: { !$0.isWhitespace }), first == "{" || first == "[" else { return nil }
        let key = item.text as NSString
        if let known = cache.object(forKey: key) { return known.pretty.isEmpty ? nil : known }
        guard let pretty = item.prettyPrintedJSON(), let summary = item.jsonStructureSummary() else {
            cache.setObject(Parsed(pretty: "", summary: ""), forKey: key)
            return nil
        }
        let parsed = Parsed(pretty: pretty, summary: summary)
        cache.setObject(parsed, forKey: key)
        return parsed
    }
}

/// When a clip last changed, in words that change once a minute at most.
struct ClipAge: View {
    let date: Date

    var body: some View {
        TimelineView(.everyMinute) { context in
            Text(Self.label(for: date, now: context.date))
        }
    }

    static func label(for date: Date, now: Date) -> String {
        let seconds = now.timeIntervalSince(date)
        if seconds < 60 { return "Now" }
        if seconds < 24 * 3600 {
            return Duration.seconds(seconds).formatted(.units(allowed: [.hours, .minutes], width: .abbreviated, maximumUnitCount: 1))
        }
        if Calendar.current.isDateInYesterday(date) { return "Yesterday" }
        return date.formatted(.dateTime.day().month(.abbreviated))
    }
}

/// Asks whether to ignore one message or everything its sender sends.
struct NotACodeButtons: View {
    let dismiss: (_ suppressSender: Bool) -> Void

    var body: some View {
        Button("Just this one") { dismiss(false) }
        Button("Always ignore this sender") { dismiss(true) }
    }
}

extension View {
    /// Gives a small control the 44-point touch area Apple asks for without changing how it looks.
    func minimumTouchTarget() -> some View {
        frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
    }
}

/// A plain button with the 44-point touch area.
struct MinimumTargetButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.minimumTouchTarget().opacity(configuration.isPressed ? 0.6 : 1)
    }
}
