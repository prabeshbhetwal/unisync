import Foundation
import SwiftUI
#if canImport(UniformTypeIdentifiers)
import UniformTypeIdentifiers
#endif

public enum PasteContentType: String, CaseIterable, Codable, Identifiable, Sendable {
    case plainText, code, url, color, image, file, richHtml
    public var id: String { rawValue }
    public var title: String {
        switch self {
        case .plainText: "Text"
        case .code: "Code"
        case .url: "Link"
        case .color: "Color"
        case .image: "Image"
        case .file: "File"
        case .richHtml: "Rich text"
        }
    }
    public var symbol: String {
        switch self {
        case .plainText: "text.alignleft"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .url: "globe"
        case .color: "paintpalette"
        case .image: "photo"
        case .file: "doc"
        case .richHtml: "textformat"
        }
    }
    public var token: String {
        switch self {
        case .plainText: "text"
        case .richHtml: "html"
        default: rawValue
        }
    }
}

public struct PasteItem: Identifiable, Codable, Hashable, Sendable {
    public var id = UUID()
    public var type: PasteContentType = .plainText
    public var text: String
    public var pinned = false
    public var tags: [String] = []
    public var originDeviceId: String? = nil
    public var updatedDeviceId: String? = nil
    public var sourceDevice = "This device"
    public var sourceApp: String? = nil
    public var createdAt = Date()
    public var updatedAt = Date()
    public var cached = true
    public var keptOffline = false
    public var byteSize: Int? = nil
    public var data: Data? = nil
    public var fileName: String? = nil
    public var mimeType: String? = nil
    public var codeLanguage: String? = nil
    public var ocrText: String? = nil
    public var imageWidth: Int? = nil
    public var imageHeight: Int? = nil
    public var clipboardHTML: String? = nil
    public var clipboardRTF: Data? = nil

    public init(
        id: UUID = UUID(),
        type: PasteContentType = .plainText,
        text: String,
        pinned: Bool = false,
        tags: [String] = [],
        originDeviceId: String? = nil,
        updatedDeviceId: String? = nil,
        sourceDevice: String = "This device",
        sourceApp: String? = nil,
        createdAt: Date = Date(),
        updatedAt: Date? = nil,
        cached: Bool = true,
        keptOffline: Bool = false,
        byteSize: Int? = nil,
        data: Data? = nil,
        fileName: String? = nil,
        mimeType: String? = nil,
        codeLanguage: String? = nil,
        ocrText: String? = nil,
        imageWidth: Int? = nil,
        imageHeight: Int? = nil,
        clipboardHTML: String? = nil,
        clipboardRTF: Data? = nil
    ) {
        self.id = id
        self.type = type
        self.text = text
        self.pinned = pinned
        self.tags = tags
        self.originDeviceId = originDeviceId
        self.updatedDeviceId = updatedDeviceId
        self.sourceDevice = sourceDevice
        self.sourceApp = sourceApp
        self.createdAt = createdAt
        self.updatedAt = updatedAt ?? createdAt
        self.cached = cached
        self.keptOffline = keptOffline
        self.byteSize = byteSize
        self.data = data
        self.fileName = fileName
        self.mimeType = mimeType
        self.codeLanguage = codeLanguage
        self.ocrText = ocrText
        self.imageWidth = imageWidth
        self.imageHeight = imageHeight
        self.clipboardHTML = clipboardHTML
        self.clipboardRTF = clipboardRTF
    }

    /// Promotes a re-copied clip into canonical history order (`pinned DESC, updatedAt DESC`) without duplicates.
    public static func promoteInList(_ items: [PasteItem], promoted: PasteItem) -> [PasteItem] {
        var next = items.filter { $0.id != promoted.id }
        next.insert(promoted, at: 0)
        return next.sorted { lhs, rhs in
            if lhs.pinned != rhs.pinned {
                return lhs.pinned && !rhs.pinned
            }
            return lhs.updatedAt > rhs.updatedAt
        }
    }
}

public enum TransportTier: String, Codable, Sendable {
    case lan, meshVpn, p2p, relay, offline, seenOnLan
    public var title: String {
        switch self {
        case .lan: "LAN"
        case .meshVpn: "Tailscale"
        case .p2p: "P2P"
        case .relay: "Relay"
        case .offline: "Offline"
        case .seenOnLan: "Seen on LAN"
        }
    }
    public var statusTitle: String {
        switch self {
        case .lan, .meshVpn, .p2p, .relay: "Online"
        case .seenOnLan: "Nearby"
        case .offline: "Offline"
        }
    }
    public var statusColorToken: String {
        switch self {
        case .lan, .meshVpn, .p2p, .relay, .seenOnLan: "lan"
        case .offline: "offline"
        }
    }
    public var colorToken: String { self == .seenOnLan ? "lan" : rawValue }
}

public struct CirclePeer: Identifiable, Codable, Sendable {
    public var deviceId: String
    public var name: String
    public var platform: String
    public var transportTier: TransportTier
    public var online: Bool
    public var seenOnLan = false
    public var lastError: String? = nil
    public var directLookupReady = false
    public var directCloseReason: String? = nil
    public var irohLookupReady = false
    public var irohCloseReason: String? = nil
    public var id: String { deviceId }
    public var badgeTier: TransportTier {
        if online { return transportTier }
        if seenOnLan { return .seenOnLan }
        return .offline
    }
    public var diagnosticsLine: String {
        let direct = "Direct " + (directLookupReady ? "ready" : "not ready") + (directCloseReason.map { " · \($0)" } ?? "")
        let iroh = "iroh " + (irohLookupReady ? "ready" : "not ready") + (irohCloseReason.map { " · \($0)" } ?? "")
        return direct + " · " + iroh
    }
}

public struct CircleStatus: Sendable {
    public var peers: [CirclePeer] = []
    public var epoch: Int? = nil
    public var syncing = false
    public var viaRelay = false
    public var onlineCount: Int { peers.filter(\.online).count }
    public var label: String {
        if peers.isEmpty { return "Local only" }
        if syncing { return "Encrypted · syncing" }
        if onlineCount == 0 && viaRelay { return "Encrypted · via relay" }
        return "Encrypted · \(onlineCount) online"
    }
    public var style: String { syncing || (onlineCount == 0 && viaRelay) ? "syncing" : onlineCount > 0 ? "online" : "localOnly" }
    public var glyph: String {
        if peers.isEmpty { return "lock" }
        if syncing { return "arrow.triangle.2.circlepath" }
        if onlineCount == 0 && viaRelay { return "lock.icloud" }
        return onlineCount > 0 ? "checkmark.shield" : "shield"
    }
}

public struct PairingSession: Sendable {
    public var pin: String
    public var uri: String
    public var expiresAt: Date
    public var address: String? = nil

    /// Returns a QR-encodable payload when a `unisync://` URI or valid address+PIN is available.
    public var qrPayload: String? {
        if !uri.isEmpty { return uri }
        guard let address, !address.isEmpty, !pin.isEmpty else { return nil }
        var components = URLComponents()
        components.scheme = "unisync"
        components.host = "pair"
        components.path = "/v1/pin"
        components.queryItems = [
            URLQueryItem(name: "addr", value: address),
            URLQueryItem(name: "pin", value: pin),
        ]
        return components.string
    }
}

public struct PendingDeleteToast: Identifiable, Sendable {
    public var id: UUID { item.id }
    public var item: PasteItem
    public var index: Int
    public var expiresAt: Date
}

public struct ArrivalToast: Equatable, Sendable {
    public var id: UUID { item.id }
    public var item: PasteItem
}

public enum StatusToastKind: Equatable, Sendable {
    case info
    case success
    case warning
}

public struct StatusToast: Identifiable, Equatable, Sendable {
    public let id = UUID()
    public let text: String
    public let symbol: String
    public let kind: StatusToastKind
    public let actionTitle: String?

    public init(text: String, symbol: String = "checkmark.circle.fill", kind: StatusToastKind = .info, actionTitle: String? = nil) {
        self.text = text
        self.symbol = symbol
        self.kind = kind
        self.actionTitle = actionTitle
    }
}

public enum FeedFilter: String, CaseIterable, Identifiable, Sendable {
    case all = "All", pinned = "Pinned", text = "Text", links = "Links", code = "Code", images = "Images", files = "Files", colors = "Colors"
    public var id: String { rawValue }
    public func matches(_ item: PasteItem) -> Bool {
        switch self {
        case .all: true
        case .pinned: item.pinned
        case .text: item.type == .plainText || item.type == .richHtml
        case .links: item.type == .url
        case .code: item.type == .code
        case .images: item.type == .image
        case .files: item.type == .file
        case .colors: item.type == .color
        }
    }
}

/// Parses `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb(...)`, `rgba(...)`, `hsl(...)`, and `hsla(...)`
/// color strings into normalized sRGB + alpha values with WCAG contrast helpers.
public struct ParsedColor: Equatable, Sendable {
    public let red: Int
    public let green: Int
    public let blue: Int
    public let alpha: Double

    public init(red: Int, green: Int, blue: Int, alpha: Double = 1.0) {
        self.red = min(255, max(0, red))
        self.green = min(255, max(0, green))
        self.blue = min(255, max(0, blue))
        self.alpha = min(1.0, max(0.0, alpha))
    }

    private init(r: Int, g: Int, b: Int, a: Double) {
        self.red = min(255, max(0, r))
        self.green = min(255, max(0, g))
        self.blue = min(255, max(0, b))
        self.alpha = min(1.0, max(0.0, a))
    }

    public init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        if let hexParsed = Self.parseHex(trimmed) {
            self = hexParsed
            return
        }
        if let rgbParsed = Self.parseRGB(trimmed) {
            self = rgbParsed
            return
        }
        if let hslParsed = Self.parseHSL(trimmed) {
            self = hslParsed
            return
        }
        return nil
    }

    public var color: Color {
        Color(.sRGB, red: Double(red) / 255.0, green: Double(green) / 255.0, blue: Double(blue) / 255.0, opacity: alpha)
    }

    public var hex: String {
        if alpha < 0.999 {
            let a = Int((alpha * 255.0).rounded())
            return String(format: "#%02X%02X%02X%02X", red, green, blue, a)
        }
        return String(format: "#%02X%02X%02X", red, green, blue)
    }

    public var rgb: String {
        if alpha < 0.999 {
            return String(format: "rgba(%d, %d, %d, %.2f)", red, green, blue, alpha)
        }
        return "rgb(\(red), \(green), \(blue))"
    }

    public var hsl: String {
        let r = Double(red) / 255.0
        let g = Double(green) / 255.0
        let b = Double(blue) / 255.0
        let maxVal = max(r, g, b)
        let minVal = min(r, g, b)
        let delta = maxVal - minVal
        let lightness = (maxVal + minVal) / 2.0
        var hue = 0.0
        if delta != 0 {
            if maxVal == r {
                hue = ((g - b) / delta).truncatingRemainder(dividingBy: 6)
            } else if maxVal == g {
                hue = (b - r) / delta + 2
            } else {
                hue = (r - g) / delta + 4
            }
            hue *= 60
            if hue < 0 { hue += 360 }
        }
        let saturation = delta == 0 ? 0 : delta / (1 - abs(2 * lightness - 1))
        let h = Int(hue.rounded())
        let s = Int((saturation * 100).rounded())
        let l = Int((lightness * 100).rounded())
        if alpha < 0.999 {
            return String(format: "hsla(%d, %d%%, %d%%, %.2f)", h, s, l, alpha)
        }
        return "hsl(\(h), \(s)%, \(l)%)"
    }

    public var relativeLuminance: Double {
        func linear(_ channel: Int) -> Double {
            let c = Double(channel) / 255.0
            return c <= 0.03928 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue)
    }

    public func contrastRatio(againstWhite: Bool) -> Double {
        let l1 = againstWhite ? 1.0 : relativeLuminance
        let l2 = againstWhite ? relativeLuminance : 0.0
        return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)
    }

    // MARK: - Parsers

    private static func make(r: Int, g: Int, b: Int, a: Double = 1.0) -> ParsedColor {
        ParsedColor(r: r, g: g, b: b, a: a)
    }

    private static func parseHex(_ text: String) -> ParsedColor? {
        let raw = text.hasPrefix("#") ? String(text.dropFirst()) : text
        guard raw.allSatisfy(\.isHexDigit) else { return nil }
        switch raw.count {
        case 3:
            let chars = Array(raw)
            guard let r = Int(String([chars[0], chars[0]]), radix: 16),
                  let g = Int(String([chars[1], chars[1]]), radix: 16),
                  let b = Int(String([chars[2], chars[2]]), radix: 16) else { return nil }
            return make(r: r, g: g, b: b, a: 1.0)
        case 4:
            let chars = Array(raw)
            guard let r = Int(String([chars[0], chars[0]]), radix: 16),
                  let g = Int(String([chars[1], chars[1]]), radix: 16),
                  let b = Int(String([chars[2], chars[2]]), radix: 16),
                  let a = Int(String([chars[3], chars[3]]), radix: 16) else { return nil }
            return make(r: r, g: g, b: b, a: Double(a) / 255.0)
        case 6:
            guard let number = Int(raw, radix: 16) else { return nil }
            return make(r: (number >> 16) & 255, g: (number >> 8) & 255, b: number & 255, a: 1.0)
        case 8:
            guard let number = UInt64(raw, radix: 16) else { return nil }
            let r = Int((number >> 24) & 255)
            let g = Int((number >> 16) & 255)
            let b = Int((number >> 8) & 255)
            let a = Double(number & 255) / 255.0
            return make(r: r, g: g, b: b, a: a)
        default:
            return nil
        }
    }

    private static func parseRGB(_ text: String) -> ParsedColor? {
        let lower = text.lowercased()
        let prefix: String
        if lower.hasPrefix("rgba(") && lower.hasSuffix(")") {
            prefix = "rgba("
        } else if lower.hasPrefix("rgb(") && lower.hasSuffix(")") {
            prefix = "rgb("
        } else {
            return nil
        }
        let inner = String(lower.dropFirst(prefix.count).dropLast())
        let parts = tokenizeFunctionalArgs(inner)
        guard parts.count == 3 || parts.count == 4 else { return nil }

        func parseChannel(_ token: String) -> Int? {
            if token.hasSuffix("%"), let pct = Double(token.dropLast()) {
                guard pct >= 0 && pct <= 100 else { return nil }
                return Int((pct * 2.55).rounded())
            }
            guard let v = Double(token), v >= 0 && v <= 255 else { return nil }
            return Int(v.rounded())
        }

        guard let r = parseChannel(parts[0]),
              let g = parseChannel(parts[1]),
              let b = parseChannel(parts[2]) else { return nil }
        let a: Double
        if parts.count == 4 {
            guard let parsedA = parseAlpha(parts[3]) else { return nil }
            a = parsedA
        } else {
            a = 1.0
        }
        return make(r: r, g: g, b: b, a: a)
    }

    private static func parseHSL(_ text: String) -> ParsedColor? {
        let lower = text.lowercased()
        let prefix: String
        if lower.hasPrefix("hsla(") && lower.hasSuffix(")") {
            prefix = "hsla("
        } else if lower.hasPrefix("hsl(") && lower.hasSuffix(")") {
            prefix = "hsl("
        } else {
            return nil
        }
        let inner = String(lower.dropFirst(prefix.count).dropLast())
        let parts = tokenizeFunctionalArgs(inner)
        guard parts.count == 3 || parts.count == 4 else { return nil }

        var hueToken = parts[0]
        if hueToken.hasSuffix("deg") { hueToken = String(hueToken.dropLast(3)) }
        guard let rawH = Double(hueToken),
              parts[1].hasSuffix("%"), let rawS = Double(parts[1].dropLast()), rawS >= 0 && rawS <= 100,
              parts[2].hasSuffix("%"), let rawL = Double(parts[2].dropLast()), rawL >= 0 && rawL <= 100 else {
            return nil
        }
        let a: Double
        if parts.count == 4 {
            guard let parsedA = parseAlpha(parts[3]) else { return nil }
            a = parsedA
        } else {
            a = 1.0
        }

        let h = ((rawH.truncatingRemainder(dividingBy: 360)) + 360).truncatingRemainder(dividingBy: 360)
        let s = rawS / 100.0
        let l = rawL / 100.0
        let c = (1.0 - abs(2.0 * l - 1.0)) * s
        let x = c * (1.0 - abs((h / 60.0).truncatingRemainder(dividingBy: 2.0) - 1.0))
        let m = l - c / 2.0
        let (r1, g1, b1): (Double, Double, Double)
        switch h {
        case 0..<60: (r1, g1, b1) = (c, x, 0)
        case 60..<120: (r1, g1, b1) = (x, c, 0)
        case 120..<180: (r1, g1, b1) = (0, c, x)
        case 180..<240: (r1, g1, b1) = (0, x, c)
        case 240..<300: (r1, g1, b1) = (x, 0, c)
        default: (r1, g1, b1) = (c, 0, x)
        }
        return make(
            r: Int(((r1 + m) * 255.0).rounded()),
            g: Int(((g1 + m) * 255.0).rounded()),
            b: Int(((b1 + m) * 255.0).rounded()),
            a: a
        )
    }

    private static func parseAlpha(_ token: String) -> Double? {
        if token.hasSuffix("%"), let pct = Double(token.dropLast()), pct >= 0 && pct <= 100 {
            return pct / 100.0
        }
        guard let v = Double(token), v >= 0 && v <= 1 else { return nil }
        return v
    }

    private static func tokenizeFunctionalArgs(_ inner: String) -> [String] {
        let normalized = inner
            .replacingOccurrences(of: ",", with: " ")
            .replacingOccurrences(of: "/", with: " ")
        return normalized.split(whereSeparator: \.isWhitespace).map(String.init)
    }
}

public enum UniSyncSanitizer {
    /// Produces a safe non-dotfile filename for a materialized image attachment.
    public static func imageFilename(fileName: String?, mimeType: String?) -> String {
        let rawSegment = (fileName ?? "")
            .replacingOccurrences(of: "\\", with: "/")
            .split(separator: "/")
            .last
            .map(String.init) ?? ""
        let cleaned = rawSegment
            .replacingOccurrences(of: "\0", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)

        // Strip leading dots before removing extension so dotfiles (`.hidden.png`, `..`, `.`)
        // cannot hide files or traverse parent directories.
        let withoutLeadingDots = String(cleaned.drop(while: { $0 == "." }))
        let stem = (withoutLeadingDots as NSString).deletingPathExtension
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let strippedStem = String(stem.drop(while: { $0 == "." }))
        let safeBase = strippedStem.isEmpty ? "Image" : strippedStem

        #if canImport(UniformTypeIdentifiers)
        let ext = mimeType.flatMap { UTType(mimeType: $0)?.preferredFilenameExtension } ?? "png"
        #else
        let ext = "png"
        #endif
        return "\(safeBase).\(ext)"
    }
}
