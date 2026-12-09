import Foundation

enum PasteContentType: String, CaseIterable, Codable, Identifiable {
    case plainText, code, url, color, image, file, richHtml
    var id: String { rawValue }
    var title: String {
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
    var symbol: String {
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
    var token: String {
        switch self {
        case .plainText: "text"
        case .richHtml: "html"
        default: rawValue
        }
    }
}

struct PasteItem: Identifiable, Codable, Hashable {
    var id = UUID()
    var type: PasteContentType = .plainText
    var text: String
    var pinned = false
    var tags: [String] = []
    var originDeviceId: String? = nil
    var sourceDevice = "This device"
    var sourceApp: String? = nil
    var createdAt = Date()
    var cached = true
    var keptOffline = false
    var byteSize: Int? = nil
    var data: Data? = nil
    var fileName: String? = nil
    var mimeType: String? = nil
    var clipboardHTML: String? = nil
    var clipboardRTF: Data? = nil
}

enum TransportTier: String, Codable {
    case lan, meshVpn, p2p, relay, offline, seenOnLan
    var title: String {
        switch self {
        case .lan: "LAN"
        case .meshVpn: "Tailscale"
        case .p2p: "P2P"
        case .relay: "Relay"
        case .offline: "Offline"
        case .seenOnLan: "Seen on LAN"
        }
    }
    var colorToken: String { self == .seenOnLan ? "lan" : rawValue }
}

struct CirclePeer: Identifiable, Codable {
    var deviceId: String
    var name: String
    var platform: String
    var transportTier: TransportTier
    var online: Bool
    var seenOnLan = false
    var lastError: String? = nil
    var directLookupReady = false
    var directCloseReason: String? = nil
    var irohLookupReady = false
    var irohCloseReason: String? = nil
    var id: String { deviceId }
    var badgeTier: TransportTier {
        if online { return transportTier }
        if seenOnLan { return .seenOnLan }
        return .offline
    }
    var diagnosticsLine: String {
        let direct = "Direct " + (directLookupReady ? "ready" : "not ready") + (directCloseReason.map { " · \($0)" } ?? "")
        let iroh = "iroh " + (irohLookupReady ? "ready" : "not ready") + (irohCloseReason.map { " · \($0)" } ?? "")
        return direct + " · " + iroh
    }
}

struct CircleStatus {
    var peers: [CirclePeer] = []
    var epoch: Int? = nil
    var syncing = false
    var viaRelay = false
    var onlineCount: Int { peers.filter(\.online).count }
    var label: String {
        if peers.isEmpty { return "Local only" }
        if syncing { return "E2EE · syncing" }
        if onlineCount == 0 && viaRelay { return "E2EE · via relay" }
        return "E2EE · \(onlineCount) online"
    }
    var style: String { syncing || (onlineCount == 0 && viaRelay) ? "syncing" : onlineCount > 0 ? "online" : "localOnly" }
}

struct PairingSession {
    var pin: String
    var uri: String
    var expiresAt: Date
    var address: String? = nil
}

struct PendingDeleteToast { var item: PasteItem; var index: Int; var expiresAt: Date }
struct ArrivalToast { var item: PasteItem }

enum FeedFilter: String, CaseIterable, Identifiable {
    case all = "All", pinned = "Pinned", text = "Text", links = "Links", code = "Code", images = "Images", files = "Files", colors = "Colors"
    var id: String { rawValue }
    func matches(_ item: PasteItem) -> Bool {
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
