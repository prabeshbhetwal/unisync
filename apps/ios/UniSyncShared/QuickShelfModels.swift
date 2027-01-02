import Combine
import Foundation

// MARK: - Quick Shelf Errors

public enum QuickShelfError: LocalizedError, Equatable, Sendable {
    case invalidPayload(String)
    case workSafeLocked
    case requestFailed(String)

    public var errorDescription: String? {
        switch self {
        case .invalidPayload:
            return "Couldn’t read Quick Shelf. Pull down to refresh."
        case .workSafeLocked:
            return "Work Safe is on · Personal is locked."
        case .requestFailed(let message):
            return message
        }
    }
}

// MARK: - Spaces & Filter Enums

public enum ShelfSpaceId: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case personal
    case work

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .personal: "Personal"
        case .work: "Work"
        }
    }

    public var symbol: String {
        switch self {
        case .personal: "person.fill"
        case .work: "briefcase.fill"
        }
    }
}

public enum ShelfSpaceScope: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case work
    case personal
    case both

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .work: "Work"
        case .personal: "Personal"
        case .both: "Both"
        }
    }

    public var symbol: String {
        switch self {
        case .work: "briefcase.fill"
        case .personal: "person.fill"
        case .both: "circle.lefthalf.filled"
        }
    }

    public var nextInCycle: ShelfSpaceScope {
        switch self {
        case .work: .personal
        case .personal: .both
        case .both: .work
        }
    }
}

public enum ShelfDeviceSpaceRole: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case personal
    case work
    case dual

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .personal: "Personal"
        case .work: "Work"
        case .dual: "Dual"
        }
    }

    public func isVisible(in scope: ShelfSpaceScope, spacesEnabled: Bool) -> Bool {
        guard spacesEnabled else { return true }
        switch scope {
        case .both: return true
        case .work: return self == .work || self == .dual
        case .personal: return self == .personal || self == .dual
        }
    }
}

public enum ShelfTabKind: String, Codable, Hashable, Sendable {
    case personal
    case team
}

public enum ShelfQueryTabKind: String, Codable, Hashable, Sendable {
    case all
    case pinned
    case team
    case personalDevice = "personal_device"
    case teamDevice = "team_device"
}

/// The one set of clip filters, in the order every UniSync app shows them.
public enum ShelfTypeFilter: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case all
    case otp
    case text
    case link
    case image
    case file
    case code
    case color

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .all: "All"
        case .otp: "Codes"
        case .image: "Images"
        case .link: "Links"
        case .code: "Code"
        case .file: "Files"
        case .color: "Colors"
        case .text: "Text"
        }
    }

    public var symbol: String {
        switch self {
        case .all: "line.3.horizontal.decrease.circle"
        case .otp: "key.fill"
        case .image: "photo"
        case .link: "link"
        case .code: "chevron.left.forwardslash.chevron.right"
        case .file: "doc"
        case .color: "paintpalette"
        case .text: "text.alignleft"
        }
    }

    /// Mirrors the engine's `type_filter`, so clips that just arrived sort the same way as stored ones.
    public func matches(_ item: PasteItem) -> Bool {
        switch self {
        case .all: true
        case .otp: item.isOtp
        case .text: !item.isOtp && (item.type == .plainText || item.type == .richHtml)
        case .link: item.type == .url
        case .image: item.type == .image
        case .file: item.type == .file
        case .code: item.type == .code
        case .color: item.type == .color
        }
    }
}

public enum ShelfCopyMode: String, CaseIterable, Codable, Identifiable, Hashable, Sendable {
    case `default` = "default"
    case plain = "plain"
    case cleanUrl = "clean_url"
    case markdownLink = "markdown_link"
    case codeFence = "code_fence"
    case jsonPretty = "json_pretty"
    case jsonMinify = "json_minify"
    case ocr = "ocr"
    case colorHex = "color_hex"
    case colorRgb = "color_rgb"
    case colorOklch = "color_oklch"
    case colorCss = "color_css"

    public var id: String { rawValue }

    public var toastLabel: String {
        switch self {
        case .default: "Copied"
        case .plain: "Copied plain text"
        case .cleanUrl: "Copied clean link"
        case .markdownLink: "Copied Markdown link"
        case .codeFence: "Copied code fence"
        case .jsonPretty: "Copied formatted JSON"
        case .jsonMinify: "Copied minified JSON"
        case .ocr: "Copied text from image"
        case .colorHex: "Copied HEX"
        case .colorRgb: "Copied RGB"
        case .colorOklch: "Copied OKLCH"
        case .colorCss: "Copied CSS variable"
        }
    }
}

public enum ShelfClipActionKind: String, Codable, Hashable, Sendable {
    case delete = "delete_for_undo"
    case restore = "undo_delete"
    case keepOffline = "keep_offline"
    case syncToPeer = "sync_to_peer"
    case burnOtp = "burn_otp"
    case dismissOtp = "dismiss_otp"
    case moveSpace = "move_space"
    case bridgeSpace = "bridge_space"
    case setTags = "set_tags"
    case editText = "edit_text"
}

// MARK: - Device & Team Tab Models

public struct ShelfDeviceTab: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let deviceId: String
    public let displayName: String
    public let rawDeviceName: String
    public let localAlias: String?
    public let platform: String
    public let isSelf: Bool
    public let online: Bool
    public let isRevoked: Bool
    public let isPinnedTab: Bool
    public let pinOrder: UInt32?
    public let isHidden: Bool
    public let orderIndex: UInt32?
    public let colorSlot: Int
    public let spaceRole: ShelfDeviceSpaceRole
    public let totalClips: Int
    public let clips24h: Int
    public let hasActiveOtp: Bool
    public let lastClipMs: UInt64?
    public let lastSeenMs: UInt64?
    public let latencyMs: Double?
    public let score: Double
    public let tabKind: ShelfTabKind

    public var id: String { deviceId }

    public var normalizedColorSlot: Int {
        ((colorSlot % 8) + 8) % 8
    }

    public var platformSymbol: String {
        ShelfPlatformSymbol.symbol(for: platform)
    }

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case displayName = "display_name"
        case rawDeviceName = "raw_device_name"
        case localAlias = "local_alias"
        case platform
        case isSelf = "is_self"
        case online
        case isRevoked = "is_revoked"
        case isPinnedTab = "is_pinned_tab"
        case pinOrder = "pin_order"
        case isHidden = "is_hidden"
        case orderIndex = "order_index"
        case colorSlot = "color_slot"
        case spaceRole = "space_role"
        case totalClips = "total_clips"
        case clips24h = "clips_24h"
        case hasActiveOtp = "has_active_otp"
        case lastClipMs = "last_clip_ms"
        case lastSeenMs = "last_seen_ms"
        case latencyMs = "latency_ms"
        case score
        case tabKind = "tab_kind"
    }

    public init(
        deviceId: String,
        displayName: String,
        rawDeviceName: String? = nil,
        localAlias: String? = nil,
        platform: String = "Desktop",
        isSelf: Bool = false,
        online: Bool = false,
        isRevoked: Bool = false,
        isPinnedTab: Bool = false,
        pinOrder: UInt32? = nil,
        isHidden: Bool = false,
        orderIndex: UInt32? = nil,
        colorSlot: Int = 0,
        spaceRole: ShelfDeviceSpaceRole = .dual,
        totalClips: Int = 0,
        clips24h: Int = 0,
        hasActiveOtp: Bool = false,
        lastClipMs: UInt64? = nil,
        lastSeenMs: UInt64? = nil,
        latencyMs: Double? = nil,
        score: Double = 0,
        tabKind: ShelfTabKind = .personal
    ) {
        self.deviceId = deviceId
        self.displayName = displayName
        self.rawDeviceName = rawDeviceName ?? displayName
        self.localAlias = localAlias
        self.platform = platform
        self.isSelf = isSelf
        self.online = online
        self.isRevoked = isRevoked
        self.isPinnedTab = isPinnedTab
        self.pinOrder = pinOrder
        self.isHidden = isHidden
        self.orderIndex = orderIndex
        self.colorSlot = colorSlot
        self.spaceRole = spaceRole
        self.totalClips = totalClips
        self.clips24h = clips24h
        self.hasActiveOtp = hasActiveOtp
        self.lastClipMs = lastClipMs
        self.lastSeenMs = lastSeenMs
        self.latencyMs = latencyMs
        self.score = score
        self.tabKind = tabKind
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        deviceId = try c.decode(String.self, forKey: .deviceId)
        displayName = try c.decodeIfPresent(String.self, forKey: .displayName) ?? deviceId
        rawDeviceName = try c.decodeIfPresent(String.self, forKey: .rawDeviceName) ?? displayName
        localAlias = try c.decodeIfPresent(String.self, forKey: .localAlias)
        platform = try c.decodeIfPresent(String.self, forKey: .platform) ?? "Desktop"
        isSelf = try c.decodeIfPresent(Bool.self, forKey: .isSelf) ?? false
        online = try c.decodeIfPresent(Bool.self, forKey: .online) ?? false
        isRevoked = try c.decodeIfPresent(Bool.self, forKey: .isRevoked) ?? false
        isPinnedTab = try c.decodeIfPresent(Bool.self, forKey: .isPinnedTab) ?? false
        pinOrder = try c.decodeIfPresent(UInt32.self, forKey: .pinOrder)
        isHidden = try c.decodeIfPresent(Bool.self, forKey: .isHidden) ?? false
        orderIndex = try c.decodeIfPresent(UInt32.self, forKey: .orderIndex)
        colorSlot = try c.decodeIfPresent(Int.self, forKey: .colorSlot) ?? 0
        spaceRole = try c.decodeIfPresent(ShelfDeviceSpaceRole.self, forKey: .spaceRole) ?? .dual
        totalClips = try c.decodeIfPresent(Int.self, forKey: .totalClips) ?? 0
        clips24h = try c.decodeIfPresent(Int.self, forKey: .clips24h) ?? 0
        hasActiveOtp = try c.decodeIfPresent(Bool.self, forKey: .hasActiveOtp) ?? false
        lastClipMs = try c.decodeIfPresent(UInt64.self, forKey: .lastClipMs)
        lastSeenMs = try c.decodeIfPresent(UInt64.self, forKey: .lastSeenMs)
        latencyMs = try c.decodeIfPresent(Double.self, forKey: .latencyMs)
        score = try c.decodeIfPresent(Double.self, forKey: .score) ?? 0
        tabKind = try c.decodeIfPresent(ShelfTabKind.self, forKey: .tabKind) ?? .personal
    }
}

public struct ShelfTeamDeviceTab: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let deviceId: String
    public let displayName: String
    public let rawDeviceName: String
    public let localAlias: String?
    public let platform: String
    public let isSelf: Bool
    public let online: Bool
    public let isPinnedTab: Bool
    public let pinOrder: UInt32?
    public let isHidden: Bool
    public let orderIndex: UInt32?
    public let colorSlot: Int
    public let spaceRole: ShelfDeviceSpaceRole
    public let latencyMs: Double?
    public let teamId: String
    public let teamName: String
    public let teamMonogram: String
    public let memberId: String
    public let memberName: String
    public let inboxItemCount: Int
    public let tabKind: ShelfTabKind

    public var id: String { deviceId }

    public var normalizedColorSlot: Int {
        ((colorSlot % 8) + 8) % 8
    }

    public var platformSymbol: String {
        ShelfPlatformSymbol.symbol(for: platform)
    }

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case displayName = "display_name"
        case rawDeviceName = "raw_device_name"
        case localAlias = "local_alias"
        case platform
        case isSelf = "is_self"
        case online
        case isPinnedTab = "is_pinned_tab"
        case pinOrder = "pin_order"
        case isHidden = "is_hidden"
        case orderIndex = "order_index"
        case colorSlot = "color_slot"
        case spaceRole = "space_role"
        case latencyMs = "latency_ms"
        case teamId = "team_id"
        case teamName = "team_name"
        case teamMonogram = "team_monogram"
        case memberId = "member_id"
        case memberName = "member_name"
        case inboxItemCount = "inbox_item_count"
        case tabKind = "tab_kind"
    }

    public init(
        deviceId: String,
        displayName: String,
        rawDeviceName: String? = nil,
        localAlias: String? = nil,
        platform: String = "Desktop",
        isSelf: Bool = false,
        online: Bool = false,
        isPinnedTab: Bool = false,
        pinOrder: UInt32? = nil,
        isHidden: Bool = false,
        orderIndex: UInt32? = nil,
        colorSlot: Int = 0,
        spaceRole: ShelfDeviceSpaceRole = .work,
        latencyMs: Double? = nil,
        teamId: String,
        teamName: String,
        teamMonogram: String? = nil,
        memberId: String,
        memberName: String,
        inboxItemCount: Int = 0,
        tabKind: ShelfTabKind = .team
    ) {
        self.deviceId = deviceId
        self.displayName = displayName
        self.rawDeviceName = rawDeviceName ?? displayName
        self.localAlias = localAlias
        self.platform = platform
        self.isSelf = isSelf
        self.online = online
        self.isPinnedTab = isPinnedTab
        self.pinOrder = pinOrder
        self.isHidden = isHidden
        self.orderIndex = orderIndex
        self.colorSlot = colorSlot
        self.spaceRole = spaceRole
        self.latencyMs = latencyMs
        self.teamId = teamId
        self.teamName = teamName
        self.teamMonogram = teamMonogram ?? Self.makeMonogram(teamName)
        self.memberId = memberId
        self.memberName = memberName
        self.inboxItemCount = inboxItemCount
        self.tabKind = tabKind
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        deviceId = try c.decode(String.self, forKey: .deviceId)
        displayName = try c.decodeIfPresent(String.self, forKey: .displayName) ?? deviceId
        rawDeviceName = try c.decodeIfPresent(String.self, forKey: .rawDeviceName) ?? displayName
        localAlias = try c.decodeIfPresent(String.self, forKey: .localAlias)
        platform = try c.decodeIfPresent(String.self, forKey: .platform) ?? "Desktop"
        isSelf = try c.decodeIfPresent(Bool.self, forKey: .isSelf) ?? false
        online = try c.decodeIfPresent(Bool.self, forKey: .online) ?? false
        isPinnedTab = try c.decodeIfPresent(Bool.self, forKey: .isPinnedTab) ?? false
        pinOrder = try c.decodeIfPresent(UInt32.self, forKey: .pinOrder)
        isHidden = try c.decodeIfPresent(Bool.self, forKey: .isHidden) ?? false
        orderIndex = try c.decodeIfPresent(UInt32.self, forKey: .orderIndex)
        colorSlot = try c.decodeIfPresent(Int.self, forKey: .colorSlot) ?? 0
        spaceRole = try c.decodeIfPresent(ShelfDeviceSpaceRole.self, forKey: .spaceRole) ?? .work
        latencyMs = try c.decodeIfPresent(Double.self, forKey: .latencyMs)
        teamId = try c.decodeIfPresent(String.self, forKey: .teamId) ?? ""
        teamName = try c.decodeIfPresent(String.self, forKey: .teamName) ?? "Team"
        let decodedMonogram = try c.decodeIfPresent(String.self, forKey: .teamMonogram)
        teamMonogram = (decodedMonogram?.isEmpty == false) ? decodedMonogram! : Self.makeMonogram(teamName)
        memberId = try c.decodeIfPresent(String.self, forKey: .memberId) ?? ""
        memberName = try c.decodeIfPresent(String.self, forKey: .memberName) ?? ""
        inboxItemCount = try c.decodeIfPresent(Int.self, forKey: .inboxItemCount) ?? 0
        tabKind = try c.decodeIfPresent(ShelfTabKind.self, forKey: .tabKind) ?? .team
    }

    public static func makeMonogram(_ name: String) -> String {
        let words = name
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .split(whereSeparator: \.isWhitespace)
        if words.count >= 2 {
            return String(words[0].prefix(1) + words[1].prefix(1)).uppercased()
        }
        let cleaned = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? "TM" : String(cleaned.prefix(2)).uppercased()
    }
}

// MARK: - Shared `teams.list` Schema

public struct ShelfTeamsListResponse: Codable, Equatable, Sendable {
    public let teams: [ShelfTeamSummary]

    public init(teams: [ShelfTeamSummary] = []) {
        self.teams = teams
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        teams = try c.decodeIfPresent([ShelfTeamSummary].self, forKey: .teams) ?? []
    }
}

public struct ShelfTeamSummary: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let id: String
    public let name: String
    public let members: [ShelfTeamMemberSummary]

    public init(id: String, name: String, members: [ShelfTeamMemberSummary] = []) {
        self.id = id
        self.name = name
        self.members = members
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? "Team"
        members = try c.decodeIfPresent([ShelfTeamMemberSummary].self, forKey: .members) ?? []
    }
}

public struct ShelfTeamMemberSummary: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let id: String
    public let name: String
    public let devices: [ShelfTeamMemberDeviceSummary]

    public init(id: String, name: String, devices: [ShelfTeamMemberDeviceSummary] = []) {
        self.id = id
        self.name = name
        self.devices = devices
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        devices = try c.decodeIfPresent([ShelfTeamMemberDeviceSummary].self, forKey: .devices) ?? []
    }
}

public struct ShelfTeamMemberDeviceSummary: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let id: String
    public let name: String
    public let online: Bool

    public init(id: String, name: String, online: Bool) {
        self.id = id
        self.name = name
        self.online = online
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? id
        online = try c.decodeIfPresent(Bool.self, forKey: .online) ?? false
    }
}

// MARK: - Unified Manageable Device Tab Descriptor

public struct ShelfTabDescriptor: Equatable, Hashable, Identifiable, Sendable {
    public let deviceId: String
    public let displayName: String
    public let rawDeviceName: String
    public let localAlias: String?
    public let platform: String
    public let isSelf: Bool
    public let online: Bool
    public let isRevoked: Bool
    public let isPinnedTab: Bool
    public let pinOrder: UInt32?
    public let isHidden: Bool
    public let orderIndex: UInt32?
    public let colorSlot: Int
    public let spaceRole: ShelfDeviceSpaceRole
    public let totalClips: Int
    public let hasActiveOtp: Bool
    public let latencyMs: Double?
    public let lastSeenMs: UInt64?
    public let tabKind: ShelfTabKind
    public let teamId: String?
    public let teamName: String?
    public let teamMonogram: String?
    public let memberId: String?
    public let memberName: String?

    public var id: String { deviceId }
    public var isTeam: Bool { tabKind == .team }
    public var normalizedColorSlot: Int { ((colorSlot % 8) + 8) % 8 }
    public var platformSymbol: String { ShelfPlatformSymbol.symbol(for: platform) }

    public init(from personal: ShelfDeviceTab) {
        deviceId = personal.deviceId
        displayName = personal.displayName
        rawDeviceName = personal.rawDeviceName
        localAlias = personal.localAlias
        platform = personal.platform
        isSelf = personal.isSelf
        online = personal.online
        isRevoked = personal.isRevoked
        isPinnedTab = personal.isPinnedTab
        pinOrder = personal.pinOrder
        isHidden = personal.isHidden
        orderIndex = personal.orderIndex
        colorSlot = personal.normalizedColorSlot
        spaceRole = personal.spaceRole
        totalClips = personal.totalClips
        hasActiveOtp = personal.hasActiveOtp
        latencyMs = personal.latencyMs
        lastSeenMs = personal.lastSeenMs
        tabKind = .personal
        teamId = nil
        teamName = nil
        teamMonogram = nil
        memberId = nil
        memberName = nil
    }

    public init(from team: ShelfTeamDeviceTab) {
        deviceId = team.deviceId
        displayName = team.displayName
        rawDeviceName = team.rawDeviceName
        localAlias = team.localAlias
        platform = team.platform
        isSelf = false
        online = team.online
        isRevoked = false
        isPinnedTab = team.isPinnedTab
        pinOrder = team.pinOrder
        isHidden = team.isHidden
        orderIndex = team.orderIndex
        colorSlot = team.normalizedColorSlot
        spaceRole = team.spaceRole
        totalClips = team.inboxItemCount
        hasActiveOtp = false
        latencyMs = team.latencyMs
        lastSeenMs = nil
        tabKind = .team
        teamId = team.teamId
        teamName = team.teamName
        teamMonogram = team.teamMonogram
        memberId = team.memberId
        memberName = team.memberName
    }
}

public enum ShelfPlatformSymbol {
    public static func symbol(for platform: String) -> String {
        let lower = platform.lowercased()
        if lower.contains("mac") || lower.contains("darwin") { return "laptopcomputer" }
        if lower.contains("ipad") { return "ipad" }
        if lower.contains("ios") || lower.contains("iphone") { return "iphone" }
        if lower.contains("android") { return "iphone.gen3" }
        if lower.contains("win") { return "desktopcomputer" }
        if lower.contains("linux") { return "display" }
        return "laptopcomputer"
    }

    public static func deterministicColorSlot(for hexId: String) -> Int {
        var acc = 0
        for byte in hexId.utf8 {
            acc = (acc &* 31 &+ Int(byte)) & 0x7FFF_FFFF
        }
        return acc % 8
    }
}

// MARK: - Clip & Team Inbox Models

public struct ShelfColorInfo: Codable, Equatable, Hashable, Sendable {
    public let r: Int
    public let g: Int
    public let b: Int
    public let a: Int
    public let hex: String

    public init(r: Int, g: Int, b: Int, a: Int = 255, hex: String) {
        self.r = r
        self.g = g
        self.b = b
        self.a = a
        self.hex = hex
    }

    public var parsedColor: ParsedColor {
        ParsedColor(red: r, green: g, blue: b, alpha: Double(a) / 255.0)
    }

    public var formattedHex: String {
        hex.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
    }

    public var cssVariable: String {
        let bare = formattedHex.replacingOccurrences(of: "#", with: "").lowercased()
        return "--color-\(bare): \(formattedHex);"
    }
}

public struct ShelfFileEntry: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let relativePath: String
    public let sizeBytes: UInt64
    public let isDir: Bool

    public var id: String { relativePath }

    enum CodingKeys: String, CodingKey {
        case relativePath = "relative_path"
        case sizeBytes = "size_bytes"
        case isDir = "is_dir"
    }

    public init(relativePath: String, sizeBytes: UInt64, isDir: Bool = false) {
        self.relativePath = relativePath
        self.sizeBytes = sizeBytes
        self.isDir = isDir
    }
}

public struct ShelfClip: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let id: String
    public let originDeviceId: String
    public let originDeviceName: String
    public let createdMs: UInt64
    public let updatedMs: UInt64
    public let copiedMs: UInt64
    public let copiedLogical: UInt32
    public let updatedDeviceId: String?
    public let primaryType: String
    public let previewText: String
    public let clipboardHtml: String?
    public let sourceAppId: String?
    public let sourceAppName: String?
    public let isCodeSnippet: Bool
    public let codeLanguage: String?
    public let colorInfo: ShelfColorInfo?
    public var isPinned: Bool
    public var keptOffline: Bool
    public let gatedPeerIds: [String]
    public let ackedPeerIds: [String]
    public let tags: [String]
    public let ocrText: String?
    public let urlTitle: String?
    public let totalSizeBytes: UInt64
    public let fileName: String?
    public let fileEntries: [ShelfFileEntry]
    public let imageWidth: Int?
    public let imageHeight: Int?
    public let thumbnailB64: String?
    public let mimeType: String?
    public let blobCached: Bool
    public let blobCachedLocally: Bool
    public let expiresAtMs: UInt64?
    public let otpInfo: OtpInfo?
    public let smartLens: SmartLens?
    public let detectedEntities: [DetectedEntity]
    public var spaceId: ShelfSpaceId
    public var isBridged: Bool
    public var bridgedExpiresAtMs: UInt64?

    enum CodingKeys: String, CodingKey {
        case id
        case originDeviceId = "origin_device_id"
        case originDeviceName = "origin_device_name"
        case createdMs = "created_ms"
        case updatedMs = "updated_ms"
        case copiedMs = "copied_ms"
        case copiedLogical = "copied_logical"
        case updatedDeviceId = "updated_device_id"
        case primaryType = "primary_type"
        case previewText = "preview_text"
        case clipboardHtml = "clipboard_html"
        case sourceAppId = "source_app_id"
        case sourceAppName = "source_app_name"
        case isCodeSnippet = "is_code_snippet"
        case codeLanguage = "code_language"
        case colorInfo = "color_info"
        case isPinned = "is_pinned"
        case keptOffline = "kept_offline"
        case gatedPeerIds = "gated_peer_ids"
        case ackedPeerIds = "acked_peer_ids"
        case tags
        case ocrText = "ocr_text"
        case urlTitle = "url_title"
        case totalSizeBytes = "total_size_bytes"
        case fileName = "file_name"
        case fileEntries = "file_entries"
        case imageWidth = "image_width"
        case imageHeight = "image_height"
        case thumbnailB64 = "thumbnail_b64"
        case mimeType = "mime_type"
        case blobCached = "blob_cached"
        case blobCachedLocally = "blob_cached_locally"
        case expiresAtMs = "expires_at_ms"
        case otpInfo = "otp_info"
        case smartLens = "smart_lens"
        case detectedEntities = "detected_entities"
        case spaceId = "space_id"
        case isBridged = "is_bridged"
        case bridgedExpiresAtMs = "bridged_expires_at_ms"
    }

    public init(
        id: String,
        originDeviceId: String,
        originDeviceName: String,
        createdMs: UInt64,
        updatedMs: UInt64? = nil,
        copiedMs: UInt64? = nil,
        copiedLogical: UInt32 = 0,
        updatedDeviceId: String? = nil,
        primaryType: String = "Text",
        previewText: String,
        clipboardHtml: String? = nil,
        sourceAppId: String? = nil,
        sourceAppName: String? = nil,
        isCodeSnippet: Bool = false,
        codeLanguage: String? = nil,
        colorInfo: ShelfColorInfo? = nil,
        isPinned: Bool = false,
        keptOffline: Bool = false,
        gatedPeerIds: [String] = [],
        ackedPeerIds: [String] = [],
        tags: [String] = [],
        ocrText: String? = nil,
        urlTitle: String? = nil,
        totalSizeBytes: UInt64 = 0,
        fileName: String? = nil,
        fileEntries: [ShelfFileEntry] = [],
        imageWidth: Int? = nil,
        imageHeight: Int? = nil,
        thumbnailB64: String? = nil,
        mimeType: String? = nil,
        blobCached: Bool = true,
        blobCachedLocally: Bool? = nil,
        expiresAtMs: UInt64? = nil,
        otpInfo: OtpInfo? = nil,
        smartLens: SmartLens? = nil,
        detectedEntities: [DetectedEntity] = [],
        spaceId: ShelfSpaceId = .personal,
        isBridged: Bool = false,
        bridgedExpiresAtMs: UInt64? = nil
    ) {
        self.id = id
        self.originDeviceId = originDeviceId
        self.originDeviceName = originDeviceName
        self.createdMs = createdMs
        self.updatedMs = updatedMs ?? createdMs
        self.copiedMs = copiedMs ?? createdMs
        self.copiedLogical = copiedLogical
        self.updatedDeviceId = updatedDeviceId
        self.primaryType = primaryType
        self.previewText = previewText
        self.clipboardHtml = clipboardHtml
        self.sourceAppId = sourceAppId
        self.sourceAppName = sourceAppName
        self.isCodeSnippet = isCodeSnippet
        self.codeLanguage = codeLanguage
        self.colorInfo = colorInfo
        self.isPinned = isPinned
        self.keptOffline = keptOffline
        self.gatedPeerIds = gatedPeerIds
        self.ackedPeerIds = ackedPeerIds
        self.tags = tags
        self.ocrText = ocrText
        self.urlTitle = urlTitle
        self.totalSizeBytes = totalSizeBytes
        self.fileName = fileName
        self.fileEntries = fileEntries
        self.imageWidth = imageWidth
        self.imageHeight = imageHeight
        self.thumbnailB64 = thumbnailB64
        self.mimeType = mimeType
        self.blobCached = blobCached
        self.blobCachedLocally = blobCachedLocally ?? blobCached
        self.expiresAtMs = expiresAtMs
        self.otpInfo = otpInfo
        self.smartLens = smartLens
        self.detectedEntities = detectedEntities
        self.spaceId = spaceId
        self.isBridged = isBridged
        self.bridgedExpiresAtMs = bridgedExpiresAtMs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        originDeviceId = try c.decodeIfPresent(String.self, forKey: .originDeviceId) ?? ""
        originDeviceName = try c.decodeIfPresent(String.self, forKey: .originDeviceName) ?? "This device"
        createdMs = try c.decodeIfPresent(UInt64.self, forKey: .createdMs) ?? 0
        updatedMs = try c.decodeIfPresent(UInt64.self, forKey: .updatedMs) ?? createdMs
        copiedMs = try c.decodeIfPresent(UInt64.self, forKey: .copiedMs) ?? createdMs
        copiedLogical = try c.decodeIfPresent(UInt32.self, forKey: .copiedLogical) ?? 0
        updatedDeviceId = try c.decodeIfPresent(String.self, forKey: .updatedDeviceId)
        primaryType = try c.decodeIfPresent(String.self, forKey: .primaryType) ?? "Text"
        previewText = try c.decodeIfPresent(String.self, forKey: .previewText) ?? ""
        clipboardHtml = try c.decodeIfPresent(String.self, forKey: .clipboardHtml)
        sourceAppId = try c.decodeIfPresent(String.self, forKey: .sourceAppId)
        sourceAppName = try c.decodeIfPresent(String.self, forKey: .sourceAppName)
        isCodeSnippet = try c.decodeIfPresent(Bool.self, forKey: .isCodeSnippet) ?? false
        codeLanguage = try c.decodeIfPresent(String.self, forKey: .codeLanguage)
        colorInfo = try c.decodeIfPresent(ShelfColorInfo.self, forKey: .colorInfo)
        isPinned = try c.decodeIfPresent(Bool.self, forKey: .isPinned) ?? false
        keptOffline = try c.decodeIfPresent(Bool.self, forKey: .keptOffline) ?? false
        gatedPeerIds = try c.decodeIfPresent([String].self, forKey: .gatedPeerIds) ?? []
        ackedPeerIds = try c.decodeIfPresent([String].self, forKey: .ackedPeerIds) ?? []
        tags = try c.decodeIfPresent([String].self, forKey: .tags) ?? []
        ocrText = try c.decodeIfPresent(String.self, forKey: .ocrText)
        urlTitle = try c.decodeIfPresent(String.self, forKey: .urlTitle)
        totalSizeBytes = try c.decodeIfPresent(UInt64.self, forKey: .totalSizeBytes) ?? 0
        fileName = try c.decodeIfPresent(String.self, forKey: .fileName)
        fileEntries = try c.decodeIfPresent([ShelfFileEntry].self, forKey: .fileEntries) ?? []
        imageWidth = try c.decodeIfPresent(Int.self, forKey: .imageWidth)
        imageHeight = try c.decodeIfPresent(Int.self, forKey: .imageHeight)
        thumbnailB64 = try c.decodeIfPresent(String.self, forKey: .thumbnailB64)
        mimeType = try c.decodeIfPresent(String.self, forKey: .mimeType)
        let cached = try c.decodeIfPresent(Bool.self, forKey: .blobCached)
        let cachedLocally = try c.decodeIfPresent(Bool.self, forKey: .blobCachedLocally)
        blobCached = cached ?? cachedLocally ?? true
        blobCachedLocally = cachedLocally ?? cached ?? true
        expiresAtMs = try c.decodeIfPresent(UInt64.self, forKey: .expiresAtMs)
        otpInfo = try c.decodeIfPresent(OtpInfo.self, forKey: .otpInfo)
        smartLens = try c.decodeIfPresent(SmartLens.self, forKey: .smartLens)
        detectedEntities = try c.decodeIfPresent([DetectedEntity].self, forKey: .detectedEntities) ?? []
        spaceId = try c.decodeIfPresent(ShelfSpaceId.self, forKey: .spaceId) ?? .personal
        isBridged = try c.decodeIfPresent(Bool.self, forKey: .isBridged) ?? false
        bridgedExpiresAtMs = try c.decodeIfPresent(UInt64.self, forKey: .bridgedExpiresAtMs)
    }

    public var isOtp: Bool { otpInfo != nil }

    public var contentType: PasteContentType {
        switch primaryType {
        case "Text": return isCodeSnippet ? .code : .plainText
        case "Url": return .url
        case "Html", "Rtf": return .richHtml
        case "Color": return .color
        case "Image": return .image
        case "File": return .file
        default: return .plainText
        }
    }

    public var typeDisplayLabel: String {
        if otpInfo != nil { return "Verification code" }
        if primaryType == "Image" { return "Screenshot" }
        if primaryType == "Color" { return "Color" }
        if primaryType == "File" {
            if let ext = fileName?.split(separator: ".").last, !ext.isEmpty, ext.count <= 5 {
                return "\(ext.uppercased()) File"
            }
            return "File"
        }
        if isCodeSnippet {
            if let lang = codeLanguage, !lang.isEmpty { return lang }
            return "Code"
        }
        if primaryType == "Url" {
            return UniSyncURLCleaner.hasTrackingParameters(previewText) ? "Clean link" : "Link"
        }
        if primaryType == "Html" || primaryType == "Rtf" { return "Styled text" }
        return "Plain text"
    }

    public var createdAt: Date {
        Date(timeIntervalSince1970: Double(createdMs) / 1000.0)
    }

    public var updatedAt: Date {
        Date(timeIntervalSince1970: Double(updatedMs) / 1000.0)
    }

    public var copiedAt: Date {
        Date(timeIntervalSince1970: Double(copiedMs) / 1000.0)
    }

    public var expiresAt: Date? {
        expiresAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
    }

    public func isOtpExpired(at now: Date = Date()) -> Bool {
        guard let expiresAt else { return false }
        return expiresAt <= now
    }

    public var isAttachment: Bool {
        primaryType == "File" || primaryType == "Image"
    }

    public var parsedColor: ParsedColor? {
        if let colorInfo { return colorInfo.parsedColor }
        if primaryType == "Color" { return ParsedColor(previewText) }
        return nil
    }

    public var thumbnailData: Data? {
        thumbnailB64.flatMap { Data(base64Encoded: $0) }
    }

    /// Converts this workspace shelf clip to a `PasteItem` compatible with `UniSyncStore`,
    /// `PasteDetailSheet`, `ClipboardShareView`, and delivery receipt helpers.
    public func toPasteItem() -> PasteItem {
        let resolvedUUID = UUID(uuidString: id) ?? UUID()
        return PasteItem(
            id: resolvedUUID,
            type: contentType,
            text: previewText.isEmpty ? (fileName ?? "") : previewText,
            pinned: isPinned,
            tags: tags,
            originDeviceId: originDeviceId.isEmpty ? nil : originDeviceId,
            updatedDeviceId: updatedDeviceId,
            sourceDevice: originDeviceName,
            sourceApp: sourceAppName,
            createdAt: createdAt,
            updatedAt: updatedAt,
            copiedAt: copiedAt,
            copiedLogical: copiedLogical,
            cached: blobCachedLocally,
            keptOffline: keptOffline,
            ackedPeerIds: ackedPeerIds,
            gatedPeerIds: gatedPeerIds,
            byteSize: Int(clamping: totalSizeBytes),
            data: thumbnailData,
            fileName: fileName,
            mimeType: mimeType,
            codeLanguage: codeLanguage,
            ocrText: ocrText,
            urlTitle: urlTitle,
            imageWidth: imageWidth,
            imageHeight: imageHeight,
            clipboardHTML: clipboardHtml,
            clipboardRTF: nil,
            otpInfo: otpInfo,
            expiresAtMs: expiresAtMs,
            smartLens: smartLens,
            detectedEntities: detectedEntities
        )
    }
}

// MARK: - Hits, Preferences & Spaces Schemas

public struct ShelfDeviceHitCount: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let deviceId: String
    public let deviceName: String
    public let hitCount: Int

    public var id: String { deviceId }

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case deviceName = "device_name"
        case hitCount = "hit_count"
    }

    public init(deviceId: String, deviceName: String, hitCount: Int) {
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.hitCount = hitCount
    }
}

public struct ShelfDeviceTabPrefItem: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let deviceId: String
    public var localAlias: String?
    public var colorSlot: Int?
    public var isPinnedTab: Bool
    public var pinOrder: UInt32?
    public var isHidden: Bool
    public var orderIndex: UInt32?
    public var updatedAtMs: UInt64

    public var id: String { deviceId }

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case localAlias = "local_alias"
        case colorSlot = "color_slot"
        case isPinnedTab = "is_pinned_tab"
        case pinOrder = "pin_order"
        case isHidden = "is_hidden"
        case orderIndex = "order_index"
        case updatedAtMs = "updated_at_ms"
    }

    public init(
        deviceId: String,
        localAlias: String? = nil,
        colorSlot: Int? = nil,
        isPinnedTab: Bool = false,
        pinOrder: UInt32? = nil,
        isHidden: Bool = false,
        orderIndex: UInt32? = nil,
        updatedAtMs: UInt64 = 0
    ) {
        self.deviceId = deviceId
        self.localAlias = localAlias
        self.colorSlot = colorSlot
        self.isPinnedTab = isPinnedTab
        self.pinOrder = pinOrder
        self.isHidden = isHidden
        self.orderIndex = orderIndex
        self.updatedAtMs = updatedAtMs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        deviceId = try c.decode(String.self, forKey: .deviceId)
        localAlias = try c.decodeIfPresent(String.self, forKey: .localAlias)
        colorSlot = try c.decodeIfPresent(Int.self, forKey: .colorSlot)
        isPinnedTab = try c.decodeIfPresent(Bool.self, forKey: .isPinnedTab) ?? false
        pinOrder = try c.decodeIfPresent(UInt32.self, forKey: .pinOrder)
        isHidden = try c.decodeIfPresent(Bool.self, forKey: .isHidden) ?? false
        orderIndex = try c.decodeIfPresent(UInt32.self, forKey: .orderIndex)
        updatedAtMs = try c.decodeIfPresent(UInt64.self, forKey: .updatedAtMs) ?? 0
    }
}

public struct ShelfPrefs: Codable, Equatable, Hashable, Sendable {
    public var defaultTab: String
    public var tabOrder: [String]
    public var hiddenDeviceIds: [String]
    public var devicePrefs: [ShelfDeviceTabPrefItem]

    public static let empty = ShelfPrefs(
        defaultTab: "all",
        tabOrder: [],
        hiddenDeviceIds: [],
        devicePrefs: []
    )

    enum CodingKeys: String, CodingKey {
        case defaultTab = "default_tab"
        case tabOrder = "tab_order"
        case hiddenDeviceIds = "hidden_device_ids"
        case devicePrefs = "device_prefs"
    }

    public init(
        defaultTab: String = "all",
        tabOrder: [String] = [],
        hiddenDeviceIds: [String] = [],
        devicePrefs: [ShelfDeviceTabPrefItem] = []
    ) {
        self.defaultTab = defaultTab
        self.tabOrder = tabOrder
        self.hiddenDeviceIds = hiddenDeviceIds
        self.devicePrefs = devicePrefs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        defaultTab = try c.decodeIfPresent(String.self, forKey: .defaultTab) ?? "all"
        tabOrder = try c.decodeIfPresent([String].self, forKey: .tabOrder) ?? []
        hiddenDeviceIds = try c.decodeIfPresent([String].self, forKey: .hiddenDeviceIds) ?? []
        devicePrefs = try c.decodeIfPresent([ShelfDeviceTabPrefItem].self, forKey: .devicePrefs) ?? []
    }
}

public struct ShelfSpaceRoutingRule: Codable, Equatable, Hashable, Identifiable, Sendable {
    public let ruleId: String
    public let matchKind: String
    public let pattern: String
    public let targetSpace: ShelfSpaceId
    public let priority: Int
    public let enabled: Bool

    public var id: String { ruleId }

    enum CodingKeys: String, CodingKey {
        case ruleId = "rule_id"
        case matchKind = "match_kind"
        case pattern
        case targetSpace = "target_space"
        case priority
        case enabled
    }
}

public struct ShelfSpacesInfo: Codable, Equatable, Hashable, Sendable {
    public var enabled: Bool
    public var activeScope: ShelfSpaceScope
    public var effectiveScope: ShelfSpaceScope
    public var workSafe: Bool
    public var personalLocked: Bool
    public var autoDetectAppSpace: Bool
    public var requireBiometricPersonalUnlock: Bool
    public var deviceRoles: [String: ShelfDeviceSpaceRole]
    public var routingRules: [ShelfSpaceRoutingRule]

    public static let disabled = ShelfSpacesInfo(
        enabled: false,
        activeScope: .both,
        effectiveScope: .both,
        workSafe: false,
        personalLocked: false,
        autoDetectAppSpace: false,
        requireBiometricPersonalUnlock: false,
        deviceRoles: [:],
        routingRules: []
    )

    enum CodingKeys: String, CodingKey {
        case enabled
        case activeScope = "active_scope"
        case effectiveScope = "effective_scope"
        case workSafe = "work_safe"
        case personalLocked = "personal_locked"
        case autoDetectAppSpace = "auto_detect_app_space"
        case requireBiometricPersonalUnlock = "require_biometric_personal_unlock"
        case deviceRoles = "device_roles"
        case routingRules = "routing_rules"
    }

    public init(
        enabled: Bool = false,
        activeScope: ShelfSpaceScope = .both,
        effectiveScope: ShelfSpaceScope? = nil,
        workSafe: Bool = false,
        personalLocked: Bool? = nil,
        autoDetectAppSpace: Bool = false,
        requireBiometricPersonalUnlock: Bool = false,
        deviceRoles: [String: ShelfDeviceSpaceRole] = [:],
        routingRules: [ShelfSpaceRoutingRule] = []
    ) {
        self.enabled = enabled
        self.activeScope = activeScope
        self.workSafe = workSafe
        self.effectiveScope = effectiveScope ?? ((enabled && workSafe) ? .work : activeScope)
        self.personalLocked = personalLocked ?? (enabled && workSafe)
        self.autoDetectAppSpace = autoDetectAppSpace
        self.requireBiometricPersonalUnlock = requireBiometricPersonalUnlock
        self.deviceRoles = deviceRoles
        self.routingRules = routingRules
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? false
        activeScope = try c.decodeIfPresent(ShelfSpaceScope.self, forKey: .activeScope) ?? .both
        workSafe = try c.decodeIfPresent(Bool.self, forKey: .workSafe) ?? false
        effectiveScope = try c.decodeIfPresent(ShelfSpaceScope.self, forKey: .effectiveScope)
            ?? ((enabled && workSafe) ? .work : activeScope)
        personalLocked = try c.decodeIfPresent(Bool.self, forKey: .personalLocked) ?? (enabled && workSafe)
        autoDetectAppSpace = try c.decodeIfPresent(Bool.self, forKey: .autoDetectAppSpace) ?? false
        requireBiometricPersonalUnlock = try c.decodeIfPresent(Bool.self, forKey: .requireBiometricPersonalUnlock) ?? false
        deviceRoles = try c.decodeIfPresent([String: ShelfDeviceSpaceRole].self, forKey: .deviceRoles) ?? [:]
        routingRules = try c.decodeIfPresent([ShelfSpaceRoutingRule].self, forKey: .routingRules) ?? []
    }
}

// MARK: - Wire Response Models

public struct ShelfStateResponse: Codable, Equatable, Sendable {
    public let localDeviceId: String
    public let devices: [ShelfDeviceTab]
    public let zeroClipDevices: [ShelfDeviceTab]
    public let archivedDevices: [ShelfDeviceTab]
    public let teamDevices: [ShelfTeamDeviceTab]
    public let activeTeamCirclesCount: Int
    public let unreadTeamInboxCount: Int
    public let pinnedCount: Int
    public let totalPersonalClips: Int
    public let spaces: ShelfSpacesInfo
    public let spacesEnabled: Bool
    public let activeSpace: ShelfSpaceScope
    public let effectiveSpace: ShelfSpaceScope
    public let workSafe: Bool
    public let prefs: ShelfPrefs

    enum CodingKeys: String, CodingKey {
        case localDeviceId = "local_device_id"
        case devices
        case zeroClipDevices = "zero_clip_devices"
        case archivedDevices = "archived_devices"
        case teamDevices = "team_devices"
        case activeTeamCirclesCount = "active_team_circles_count"
        case unreadTeamInboxCount = "unread_team_inbox_count"
        case pinnedCount = "pinned_count"
        case totalPersonalClips = "total_personal_clips"
        case spaces
        case spacesEnabled = "spaces_enabled"
        case activeSpace = "active_space"
        case effectiveSpace = "effective_space"
        case workSafe = "work_safe"
        case prefs
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        localDeviceId = try c.decodeIfPresent(String.self, forKey: .localDeviceId) ?? ""
        devices = try c.decodeIfPresent([ShelfDeviceTab].self, forKey: .devices) ?? []
        zeroClipDevices = try c.decodeIfPresent([ShelfDeviceTab].self, forKey: .zeroClipDevices) ?? []
        archivedDevices = try c.decodeIfPresent([ShelfDeviceTab].self, forKey: .archivedDevices) ?? []
        teamDevices = try c.decodeIfPresent([ShelfTeamDeviceTab].self, forKey: .teamDevices) ?? []
        activeTeamCirclesCount = try c.decodeIfPresent(Int.self, forKey: .activeTeamCirclesCount) ?? 0
        unreadTeamInboxCount = try c.decodeIfPresent(Int.self, forKey: .unreadTeamInboxCount) ?? 0
        pinnedCount = try c.decodeIfPresent(Int.self, forKey: .pinnedCount) ?? 0
        totalPersonalClips = try c.decodeIfPresent(Int.self, forKey: .totalPersonalClips) ?? 0
        let decodedSpaces = try c.decodeIfPresent(ShelfSpacesInfo.self, forKey: .spaces)
        let topEnabled = try c.decodeIfPresent(Bool.self, forKey: .spacesEnabled)
        let topActive = try c.decodeIfPresent(ShelfSpaceScope.self, forKey: .activeSpace)
        let topEffective = try c.decodeIfPresent(ShelfSpaceScope.self, forKey: .effectiveSpace)
        let topWorkSafe = try c.decodeIfPresent(Bool.self, forKey: .workSafe)
        let resolvedSpaces = decodedSpaces ?? ShelfSpacesInfo(
            enabled: topEnabled ?? false,
            activeScope: topActive ?? .both,
            effectiveScope: topEffective ?? topActive ?? .both,
            workSafe: topWorkSafe ?? false
        )
        spaces = resolvedSpaces
        spacesEnabled = topEnabled ?? resolvedSpaces.enabled
        activeSpace = topActive ?? resolvedSpaces.activeScope
        workSafe = topWorkSafe ?? resolvedSpaces.workSafe
        effectiveSpace = topEffective ?? resolvedSpaces.effectiveScope
        prefs = try c.decodeIfPresent(ShelfPrefs.self, forKey: .prefs) ?? .empty
    }
}

public struct ShelfQueryResponse: Codable, Equatable, Sendable {
    public let tab: String
    public let tabKind: ShelfQueryTabKind
    public let query: String
    public let typeFilter: ShelfTypeFilter
    public let effectiveSpace: ShelfSpaceScope
    public let spacesEnabled: Bool
    public let workSafe: Bool
    public let items: [ShelfClip]
    public let nextCursor: String?
    public let hasMore: Bool
    public let totalHits: Int
    public let tabHits: Int
    public let pinnedHits: Int
    public let teamHits: Int
    public let deviceHits: [ShelfDeviceHitCount]
    public let remoteHits: [ShelfDeviceHitCount]
    public let remoteHitTotal: Int

    enum CodingKeys: String, CodingKey {
        case tab
        case tabKind = "tab_kind"
        case query
        case typeFilter = "type_filter"
        case effectiveSpace = "effective_space"
        case spacesEnabled = "spaces_enabled"
        case workSafe = "work_safe"
        case items
        case nextCursor = "next_cursor"
        case hasMore = "has_more"
        case totalHits = "total_hits"
        case tabHits = "tab_hits"
        case pinnedHits = "pinned_hits"
        case teamHits = "team_hits"
        case deviceHits = "device_hits"
        case remoteHits = "remote_hits"
        case remoteHitTotal = "remote_hit_total"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        tab = try c.decodeIfPresent(String.self, forKey: .tab) ?? "all"
        tabKind = try c.decodeIfPresent(ShelfQueryTabKind.self, forKey: .tabKind) ?? .all
        query = try c.decodeIfPresent(String.self, forKey: .query) ?? ""
        typeFilter = try c.decodeIfPresent(ShelfTypeFilter.self, forKey: .typeFilter) ?? .all
        effectiveSpace = try c.decodeIfPresent(ShelfSpaceScope.self, forKey: .effectiveSpace) ?? .both
        spacesEnabled = try c.decodeIfPresent(Bool.self, forKey: .spacesEnabled) ?? false
        workSafe = try c.decodeIfPresent(Bool.self, forKey: .workSafe) ?? false
        items = try c.decodeIfPresent([ShelfClip].self, forKey: .items) ?? []
        nextCursor = try c.decodeIfPresent(String.self, forKey: .nextCursor)
        hasMore = try c.decodeIfPresent(Bool.self, forKey: .hasMore) ?? false
        totalHits = try c.decodeIfPresent(Int.self, forKey: .totalHits) ?? items.count
        tabHits = try c.decodeIfPresent(Int.self, forKey: .tabHits) ?? items.count
        pinnedHits = try c.decodeIfPresent(Int.self, forKey: .pinnedHits) ?? 0
        teamHits = try c.decodeIfPresent(Int.self, forKey: .teamHits) ?? 0
        deviceHits = try c.decodeIfPresent([ShelfDeviceHitCount].self, forKey: .deviceHits) ?? []
        remoteHits = try c.decodeIfPresent([ShelfDeviceHitCount].self, forKey: .remoteHits) ?? []
        remoteHitTotal = try c.decodeIfPresent(Int.self, forKey: .remoteHitTotal)
            ?? remoteHits.reduce(0) { $0 + $1.hitCount }
    }
}

public struct ShelfHitsResponse: Codable, Equatable, Sendable {
    public let query: String
    public let effectiveSpace: ShelfSpaceScope
    public let totalHits: Int
    public let pinnedHits: Int
    public let teamHits: Int
    public let hits: [ShelfDeviceHitCount]

    enum CodingKeys: String, CodingKey {
        case query
        case effectiveSpace = "effective_space"
        case totalHits = "total_hits"
        case pinnedHits = "pinned_hits"
        case teamHits = "team_hits"
        case hits
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        query = try c.decodeIfPresent(String.self, forKey: .query) ?? ""
        effectiveSpace = try c.decodeIfPresent(ShelfSpaceScope.self, forKey: .effectiveSpace) ?? .both
        totalHits = try c.decodeIfPresent(Int.self, forKey: .totalHits) ?? 0
        pinnedHits = try c.decodeIfPresent(Int.self, forKey: .pinnedHits) ?? 0
        teamHits = try c.decodeIfPresent(Int.self, forKey: .teamHits) ?? 0
        hits = try c.decodeIfPresent([ShelfDeviceHitCount].self, forKey: .hits) ?? []
    }
}

public struct ShelfPrefsSetDeviceResponse: Codable, Equatable, Sendable {
    public let updated: Bool
    public let devicePref: ShelfDeviceTabPrefItem
    public let prefs: ShelfPrefs

    enum CodingKeys: String, CodingKey {
        case updated
        case devicePref = "device_pref"
        case prefs
    }
}

public struct ShelfPrefsSaveResponse: Codable, Equatable, Sendable {
    public let saved: Bool
    public let prefs: ShelfPrefs
}

public struct ShelfPrefsResetResponse: Codable, Equatable, Sendable {
    public let reset: Bool
    public let prefs: ShelfPrefs
}

public struct ShelfClipPinResponse: Codable, Equatable, Sendable {
    public let pinned: Bool
    public let changedCount: Int
    public let updatedIds: [String]
    public let pinnedCount: Int

    enum CodingKeys: String, CodingKey {
        case pinned
        case changedCount = "changed_count"
        case updatedIds = "updated_ids"
        case pinnedCount = "pinned_count"
    }
}

public struct ShelfClipCopyResponse: Codable, Equatable, Sendable {
    public let copied: Bool
    public let itemId: String
    public let mode: String
    public let text: String
    public let html: String?
    public let sensitive: Bool
    public let promoted: Bool
    public let burned: Bool
    public let primaryType: String
    public let item: ShelfClip?

    // Forward UTF-8 markup only for the original copy. Derived values and codes stay plain.
    func clipboardHTML(for requested: ShelfCopyMode, isOtp: Bool) -> String? {
        guard requested == .default, mode == requested.rawValue, !sensitive, !isOtp,
              let html, !html.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return html
    }

    enum CodingKeys: String, CodingKey {
        case copied
        case itemId = "item_id"
        case mode
        case text
        case html
        case sensitive
        case promoted
        case burned
        case primaryType = "primary_type"
        case item
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        copied = try c.decode(Bool.self, forKey: .copied)
        itemId = try c.decodeIfPresent(String.self, forKey: .itemId) ?? ""
        mode = try c.decodeIfPresent(String.self, forKey: .mode) ?? "default"
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        html = try c.decodeIfPresent(String.self, forKey: .html)
        sensitive = try c.decodeIfPresent(Bool.self, forKey: .sensitive) ?? false
        promoted = try c.decodeIfPresent(Bool.self, forKey: .promoted) ?? false
        burned = try c.decodeIfPresent(Bool.self, forKey: .burned) ?? false
        primaryType = try c.decodeIfPresent(String.self, forKey: .primaryType) ?? "Text"
        item = try c.decodeIfPresent(ShelfClip.self, forKey: .item)
    }
}

public struct ShelfClipActionResponse: Codable, Equatable, Sendable {
    public let ok: Bool
    public let action: String
    public let affectedCount: Int
    public let itemIds: [String]
    public let promotedPasteId: String?
    public let expiresAtMs: UInt64?
    public let confirmedCount: Int?
    public let item: ShelfClip?

    enum CodingKeys: String, CodingKey {
        case ok
        case action
        case affectedCount = "affected_count"
        case itemIds = "item_ids"
        case promotedPasteId = "promoted_paste_id"
        case expiresAtMs = "expires_at_ms"
        case confirmedCount = "confirmed_count"
        case item
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok) ?? true
        action = try c.decodeIfPresent(String.self, forKey: .action) ?? ""
        affectedCount = try c.decodeIfPresent(Int.self, forKey: .affectedCount) ?? 0
        itemIds = try c.decodeIfPresent([String].self, forKey: .itemIds) ?? []
        promotedPasteId = try c.decodeIfPresent(String.self, forKey: .promotedPasteId)
        expiresAtMs = try c.decodeIfPresent(UInt64.self, forKey: .expiresAtMs)
        confirmedCount = try c.decodeIfPresent(Int.self, forKey: .confirmedCount)
        item = try c.decodeIfPresent(ShelfClip.self, forKey: .item)
    }
}

/// An Undo refers to one committed deletion, even when a newer change has the same clip ID.
/// Keep the engine's revision opaque so both local and synced deletion formats round-trip.
@MainActor
final class ClipRemoval {
    let id: String
    private let revision: [String: Any]

    private init(id: String, revision: [String: Any]) {
        self.id = id
        self.revision = revision
    }

    static func delete(
        ids: [String], localOnly: Bool, scope: String, using request: QuickShelfController.WorkspaceRequester
    ) async throws -> (response: ShelfClipActionResponse, removals: [String: ClipRemoval]) {
        let raw = try await request("shelf.clip.action", [
            "action": ShelfClipActionKind.delete.rawValue, "item_ids": ids,
            "local_only": localOnly, "expected_scope": scope
        ])
        let response = try ShelfCodec.decode(ShelfClipActionResponse.self, from: raw)
        let revisions = raw["undo_revisions"] as? [String: [String: Any]] ?? [:]
        var removals: [String: ClipRemoval] = [:]
        for id in response.itemIds where ids.contains(id) {
            guard let revision = revisions[id], revision["item_id"] as? String == id else { continue }
            removals[id] = ClipRemoval(id: id, revision: revision)
        }
        return (response, removals)
    }

    func undo(using request: QuickShelfController.WorkspaceRequester) async throws -> ShelfClipActionResponse {
        let raw = try await request("shelf.clip.action", [
            "action": ShelfClipActionKind.restore.rawValue, "item_id": id, "undo_revision": revision
        ])
        return try ShelfCodec.decode(ShelfClipActionResponse.self, from: raw)
    }
}

// MARK: - Optional Field Patch Helper

public enum ShelfFieldPatch<Value: Equatable & Sendable>: Equatable, Sendable {
    case unchanged
    case clear
    case set(Value)
}

// MARK: - JSON Codec & Request Builder

public enum ShelfCodec {
    public static func decode<T: Decodable>(_ type: T.Type, from dictionary: [String: Any]) throws -> T {
        guard JSONSerialization.isValidJSONObject(dictionary) else {
            throw QuickShelfError.invalidPayload("Response object is not valid JSON.")
        }
        let data = try JSONSerialization.data(withJSONObject: dictionary)
        return try JSONDecoder().decode(T.self, from: data)
    }

    public static func encodeToDictionary<T: Encodable>(_ value: T) throws -> [String: Any] {
        let data = try JSONEncoder().encode(value)
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw QuickShelfError.invalidPayload("Encoded value is not a JSON object.")
        }
        return object
    }

    public static func queryArgs(
        tab: String,
        query: String,
        typeFilter: ShelfTypeFilter,
        spaceScope: ShelfSpaceScope?,
        pinnedOnly: Bool = false,
        limit: Int = 80,
        cursor: String? = nil,
        includeHits: Bool = true,
        includeTeamInbox: Bool = false
    ) -> [String: Any] {
        var args: [String: Any] = [
            "tab": tab,
            "query": query,
            "type_filter": typeFilter.rawValue,
            "pinned_only": pinnedOnly,
            "limit": limit,
            "include_hits": includeHits,
            "include_team_inbox": includeTeamInbox,
        ]
        if let spaceScope {
            args["space_scope"] = spaceScope.rawValue
        }
        if let cursor, !cursor.isEmpty {
            args["cursor"] = cursor
        }
        return args
    }

    public static func setDevicePrefArgs(
        deviceId: String,
        localAlias: ShelfFieldPatch<String> = .unchanged,
        colorSlot: ShelfFieldPatch<Int> = .unchanged,
        isPinnedTab: Bool? = nil,
        pinOrder: ShelfFieldPatch<UInt32> = .unchanged,
        isHidden: Bool? = nil,
        orderIndex: ShelfFieldPatch<UInt32> = .unchanged,
        renameSelf: Bool? = nil
    ) -> [String: Any] {
        var args: [String: Any] = ["device_id": deviceId]
        switch localAlias {
        case .unchanged: break
        case .clear: args["local_alias"] = NSNull()
        case .set(let alias): args["local_alias"] = alias
        }
        switch colorSlot {
        case .unchanged: break
        case .clear: args["color_slot"] = NSNull()
        case .set(let slot): args["color_slot"] = ((slot % 8) + 8) % 8
        }
        if let isPinnedTab { args["is_pinned_tab"] = isPinnedTab }
        switch pinOrder {
        case .unchanged: break
        case .clear: args["pin_order"] = NSNull()
        case .set(let order): args["pin_order"] = Int(order)
        }
        if let isHidden { args["is_hidden"] = isHidden }
        switch orderIndex {
        case .unchanged: break
        case .clear: args["order_index"] = NSNull()
        case .set(let order): args["order_index"] = Int(order)
        }
        if let renameSelf { args["rename_self"] = renameSelf }
        return args
    }
}

// MARK: - Team Device Merging & Spaces Scope Logic

public enum ShelfDeviceMerger {
    /// Merges `shelf.state.team_devices` with `teams.list` real lowercase hex device IDs,
    /// deduplicating against personal circle devices and self, applying `ShelfPrefs`, and
    /// enforcing Spaces scope visibility (Team devices are work-scoped and hidden in Personal scope).
    public static func mergeTeamDevices(
        fromState stateTeamDevices: [ShelfTeamDeviceTab],
        teamsList: ShelfTeamsListResponse?,
        personalDeviceIds: Set<String>,
        localDeviceId: String,
        prefs: ShelfPrefs,
        spacesEnabled: Bool,
        effectiveSpace: ShelfSpaceScope
    ) -> [ShelfTeamDeviceTab] {
        if spacesEnabled && effectiveSpace == .personal {
            return []
        }

        let excluded = personalDeviceIds
            .union(localDeviceId.isEmpty ? [] : [localDeviceId.lowercased()])
            .map { $0.lowercased() }
        let excludedSet = Set(excluded)

        let prefById = Dictionary(uniqueKeysWithValues: prefs.devicePrefs.map { ($0.deviceId.lowercased(), $0) })
        let hiddenSet = Set(prefs.hiddenDeviceIds.map { $0.lowercased() })
        let orderRank = Dictionary(uniqueKeysWithValues: prefs.tabOrder.enumerated().map { ($1.lowercased(), UInt32($0)) })

        var mergedById: [String: ShelfTeamDeviceTab] = [:]
        var insertionOrder: [String] = []

        for existing in stateTeamDevices {
            let key = existing.deviceId.lowercased()
            guard !key.isEmpty, !excludedSet.contains(key) else { continue }
            if mergedById[key] == nil { insertionOrder.append(key) }
            mergedById[key] = applyPrefs(to: existing, pref: prefById[key], hiddenSet: hiddenSet, orderRank: orderRank)
        }

        if let teams = teamsList?.teams {
            for team in teams {
                let monogram = ShelfTeamDeviceTab.makeMonogram(team.name)
                for member in team.members {
                    for device in member.devices {
                        let key = device.id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                        guard !key.isEmpty, !excludedSet.contains(key) else { continue }
                        if let existing = mergedById[key] {
                            let updated = ShelfTeamDeviceTab(
                                deviceId: existing.deviceId,
                                displayName: existing.displayName,
                                rawDeviceName: existing.rawDeviceName,
                                localAlias: existing.localAlias,
                                platform: existing.platform,
                                isSelf: false,
                                online: existing.online || device.online,
                                isPinnedTab: existing.isPinnedTab,
                                pinOrder: existing.pinOrder,
                                isHidden: existing.isHidden,
                                orderIndex: existing.orderIndex,
                                colorSlot: existing.colorSlot,
                                spaceRole: .work,
                                latencyMs: existing.latencyMs,
                                teamId: existing.teamId.isEmpty ? team.id : existing.teamId,
                                teamName: existing.teamName.isEmpty ? team.name : existing.teamName,
                                teamMonogram: existing.teamMonogram.isEmpty ? monogram : existing.teamMonogram,
                                memberId: existing.memberId.isEmpty ? member.id : existing.memberId,
                                memberName: existing.memberName.isEmpty ? member.name : existing.memberName,
                                inboxItemCount: existing.inboxItemCount,
                                tabKind: .team
                            )
                            mergedById[key] = applyPrefs(to: updated, pref: prefById[key], hiddenSet: hiddenSet, orderRank: orderRank)
                        } else {
                            let pref = prefById[key]
                            let alias = pref?.localAlias?.trimmingCharacters(in: .whitespacesAndNewlines)
                            let display = (alias?.isEmpty == false) ? alias! : device.name
                            let created = ShelfTeamDeviceTab(
                                deviceId: key,
                                displayName: display,
                                rawDeviceName: device.name,
                                localAlias: alias?.isEmpty == false ? alias : nil,
                                platform: inferPlatform(from: device.name),
                                isSelf: false,
                                online: device.online,
                                isPinnedTab: pref?.isPinnedTab ?? false,
                                pinOrder: pref?.pinOrder,
                                isHidden: (pref?.isHidden ?? false) || hiddenSet.contains(key),
                                orderIndex: pref?.orderIndex ?? orderRank[key],
                                colorSlot: pref?.colorSlot ?? ShelfPlatformSymbol.deterministicColorSlot(for: key),
                                spaceRole: .work,
                                latencyMs: nil,
                                teamId: team.id,
                                teamName: team.name,
                                teamMonogram: monogram,
                                memberId: member.id,
                                memberName: member.name,
                                inboxItemCount: 0,
                                tabKind: .team
                            )
                            insertionOrder.append(key)
                            mergedById[key] = created
                        }
                    }
                }
            }
        }

        let unsorted = insertionOrder.compactMap { mergedById[$0] }
        return unsorted.sorted { lhs, rhs in
            if lhs.isPinnedTab != rhs.isPinnedTab { return lhs.isPinnedTab }
            if lhs.isPinnedTab && rhs.isPinnedTab {
                let lo = lhs.pinOrder ?? UInt32.max
                let ro = rhs.pinOrder ?? UInt32.max
                if lo != ro { return lo < ro }
            }
            let li = lhs.orderIndex ?? UInt32.max
            let ri = rhs.orderIndex ?? UInt32.max
            if li != ri { return li < ri }
            if lhs.online != rhs.online { return lhs.online }
            if lhs.inboxItemCount != rhs.inboxItemCount { return lhs.inboxItemCount > rhs.inboxItemCount }
            return lhs.displayName.localizedCaseInsensitiveCompare(rhs.displayName) == .orderedAscending
        }
    }

    private static func applyPrefs(
        to device: ShelfTeamDeviceTab,
        pref: ShelfDeviceTabPrefItem?,
        hiddenSet: Set<String>,
        orderRank: [String: UInt32]
    ) -> ShelfTeamDeviceTab {
        let key = device.deviceId.lowercased()
        let alias = pref?.localAlias?.trimmingCharacters(in: .whitespacesAndNewlines) ?? device.localAlias
        let display = (alias?.isEmpty == false) ? alias! : device.rawDeviceName
        return ShelfTeamDeviceTab(
            deviceId: device.deviceId,
            displayName: display,
            rawDeviceName: device.rawDeviceName,
            localAlias: alias?.isEmpty == false ? alias : nil,
            platform: device.platform,
            isSelf: false,
            online: device.online,
            isPinnedTab: pref?.isPinnedTab ?? device.isPinnedTab,
            pinOrder: pref?.pinOrder ?? device.pinOrder,
            isHidden: (pref?.isHidden ?? device.isHidden) || hiddenSet.contains(key),
            orderIndex: pref?.orderIndex ?? device.orderIndex ?? orderRank[key],
            colorSlot: pref?.colorSlot ?? device.colorSlot,
            spaceRole: device.spaceRole,
            latencyMs: device.latencyMs,
            teamId: device.teamId,
            teamName: device.teamName,
            teamMonogram: device.teamMonogram,
            memberId: device.memberId,
            memberName: device.memberName,
            inboxItemCount: device.inboxItemCount,
            tabKind: .team
        )
    }

    private static func inferPlatform(from deviceName: String) -> String {
        let lower = deviceName.lowercased()
        if lower.contains("mac") || lower.contains("book") || lower.contains("imac") { return "macOS" }
        if lower.contains("ipad") { return "iPadOS" }
        if lower.contains("iphone") { return "iOS" }
        if lower.contains("android") || lower.contains("pixel") || lower.contains("galaxy") { return "Android" }
        if lower.contains("win") || lower.contains("pc") || lower.contains("surface") { return "Windows" }
        if lower.contains("linux") || lower.contains("ubuntu") || lower.contains("fedora") { return "Linux" }
        return "Desktop"
    }
}

// MARK: - Quick Shelf State Controller

@MainActor
public final class QuickShelfController: ObservableObject {
    public typealias WorkspaceRequester = @MainActor (_ operation: String, _ args: [String: Any]) async throws -> [String: Any]

    @Published public private(set) var isLoading = false
    @Published public private(set) var isRefreshing = false
    @Published public private(set) var isLoadingMore = false
    @Published public private(set) var isSavingPrefs = false
    @Published public var errorMessage: String?
    @Published public var noticeMessage: String?
    @Published public var undoWarning: String?

    @Published public private(set) var localDeviceId: String = ""
    @Published public private(set) var personalDevices: [ShelfDeviceTab] = []
    @Published public private(set) var zeroClipDevices: [ShelfDeviceTab] = []
    @Published public private(set) var archivedDevices: [ShelfDeviceTab] = []
    @Published public private(set) var teamDevices: [ShelfTeamDeviceTab] = []
    @Published public private(set) var activeTeamCirclesCount: Int = 0
    @Published public private(set) var unreadTeamInboxCount: Int = 0
    @Published public private(set) var pinnedCount: Int = 0
    @Published public private(set) var totalPersonalClips: Int = 0

    @Published public private(set) var spaces: ShelfSpacesInfo = .disabled
    @Published public private(set) var prefs: ShelfPrefs = .empty

    @Published public private(set) var activeTab: String = "all"
    @Published public private(set) var activeTabKind: ShelfQueryTabKind = .all
    @Published public var query: String = "" {
        didSet { if oldValue != query { clearResults() } }
    }
    @Published public private(set) var typeFilter: ShelfTypeFilter = .all

    @Published public private(set) var items: [ShelfClip] = []
    @Published public private(set) var nextCursor: String?
    @Published public private(set) var hasMore = false

    @Published public private(set) var totalHits: Int = 0
    @Published public private(set) var tabHits: Int = 0
    @Published public private(set) var pinnedHits: Int = 0
    @Published public private(set) var teamHits: Int = 0
    @Published public private(set) var deviceHits: [ShelfDeviceHitCount] = []
    @Published public private(set) var remoteHits: [ShelfDeviceHitCount] = []
    @Published public private(set) var remoteHitTotal: Int = 0

    @Published public var selectedClipIds: [String] = []
    @Published public var isSelectionMode = false
    @Published private var recentRemoval: (clip: ShelfClip, receipt: ClipRemoval)?
    public var recentlyDeletedClip: ShelfClip? { recentRemoval?.clip }

    private let requester: WorkspaceRequester
    private let searchDebounceNanoseconds: UInt64
    private let startPinned: Bool
    private var hasLoadedOnce = false
    private var queryGeneration: Int = 0
    private var debounceTask: Task<Void, Never>?
    private var stateGeneration = 0
    private var changingSpace = false
    private(set) var copying = Set<String>()

    public init(
        searchDebounceMilliseconds: UInt64 = 180,
        startPinned: Bool = false,
        requester: @escaping WorkspaceRequester
    ) {
        self.searchDebounceNanoseconds = searchDebounceMilliseconds * 1_000_000
        self.requester = requester
        self.startPinned = startPinned
        if startPinned {
            activeTab = "pinned"
            activeTabKind = .pinned
        }
    }

    // MARK: - Derived View State

    public var spacesEnabled: Bool { spaces.enabled }
    public var workSafe: Bool { spaces.enabled && spaces.workSafe }
    public var effectiveSpace: ShelfSpaceScope { workSafe ? .work : spaces.effectiveScope }

    /// Quarantined Team Inbox stays accessible & isolated across Spaces (matching desktop QuickShelf.tsx),
    /// while work-scoped `teamDevices` tabs in the strip are hidden in Personal space.
    public var showTeamTab: Bool {
        activeTeamCirclesCount > 0 || unreadTeamInboxCount > 0 || !teamDevices.isEmpty
    }

    public var isDeviceTab: Bool {
        activeTab != "all" && activeTab != "pinned" && activeTab != "team"
    }

    public var isTeamDeviceTab: Bool {
        activeTabKind == .teamDevice || teamDevices.contains { $0.deviceId.caseInsensitiveCompare(activeTab) == .orderedSame }
    }

    public var isTeamSurfaceActive: Bool {
        activeTab == "team" || isTeamDeviceTab
    }

    /// All personal + merged team devices visible in the tab strip (respecting Spaces scope and hidden prefs).
    public var visibleDeviceTabs: [ShelfTabDescriptor] {
        let personal = personalDevices
            .filter { !$0.isHidden && $0.spaceRole.isVisible(in: effectiveSpace, spacesEnabled: spacesEnabled) }
            .map(ShelfTabDescriptor.init(from:))
        let team = (spacesEnabled && effectiveSpace == .personal)
            ? []
            : teamDevices.filter { !$0.isHidden }.map(ShelfTabDescriptor.init(from:))
        return sortDescriptors(personal + team)
    }

    /// All hidden personal + team devices (for Preferences sheet Show/Hide management).
    public var hiddenDeviceTabs: [ShelfTabDescriptor] {
        let personal = personalDevices
            .filter { $0.isHidden && $0.spaceRole.isVisible(in: effectiveSpace, spacesEnabled: spacesEnabled) }
            .map(ShelfTabDescriptor.init(from:))
        let team = (spacesEnabled && effectiveSpace == .personal)
            ? []
            : teamDevices.filter { $0.isHidden }.map(ShelfTabDescriptor.init(from:))
        return sortDescriptors(personal + team)
    }

    /// All personal + team devices manageable in the Preferences sheet.
    public var allManageableDeviceTabs: [ShelfTabDescriptor] {
        let personal = personalDevices
            .filter { $0.spaceRole.isVisible(in: effectiveSpace, spacesEnabled: spacesEnabled) }
            .map(ShelfTabDescriptor.init(from:))
        let team = (spacesEnabled && effectiveSpace == .personal)
            ? []
            : teamDevices.map(ShelfTabDescriptor.init(from:))
        return sortDescriptors(personal + team)
    }

    public var activeDeviceDescriptor: ShelfTabDescriptor? {
        guard isDeviceTab else { return nil }
        if let found = allManageableDeviceTabs.first(where: { $0.deviceId.caseInsensitiveCompare(activeTab) == .orderedSame }) {
            return found
        }
        if let zero = zeroClipDevices.first(where: { $0.deviceId.caseInsensitiveCompare(activeTab) == .orderedSame }) {
            return ShelfTabDescriptor(from: zero)
        }
        if let archived = archivedDevices.first(where: { $0.deviceId.caseInsensitiveCompare(activeTab) == .orderedSame }) {
            return ShelfTabDescriptor(from: archived)
        }
        return nil
    }

    public var deviceById: [String: ShelfTabDescriptor] {
        var map: [String: ShelfTabDescriptor] = [:]
        for d in personalDevices { map[d.deviceId.lowercased()] = ShelfTabDescriptor(from: d) }
        for d in zeroClipDevices { map[d.deviceId.lowercased()] = ShelfTabDescriptor(from: d) }
        for d in archivedDevices { map[d.deviceId.lowercased()] = ShelfTabDescriptor(from: d) }
        for d in teamDevices { map[d.deviceId.lowercased()] = ShelfTabDescriptor(from: d) }
        return map
    }

    public var onlineDeviceCount: Int {
        visibleDeviceTabs.filter(\.online).count
    }

    // The engine promotes an OTP only within the filtered keyset page.
    public var visibleClips: [ShelfClip] {
        guard !isTeamSurfaceActive else { return [] }
        let now = Date()
        return items.filter { isVisible($0, at: now) }
    }

    public func isVisible(_ clip: ShelfClip, at now: Date = Date()) -> Bool {
        guard !changingSpace, !clip.isOtpExpired(at: now) else { return false }
        if !spacesEnabled { return true }
        if workSafe { return clip.spaceId == .work }
        if effectiveSpace == .both || clip.spaceId.rawValue == effectiveSpace.rawValue { return true }
        guard clip.isBridged, let expires = clip.bridgedExpiresAtMs else { return false }
        return Double(expires) > now.timeIntervalSince1970 * 1000
    }

    public var nextExpiry: Date? {
        items.compactMap { clip -> Date? in
            if spacesEnabled && effectiveSpace != .both && clip.spaceId.rawValue != effectiveSpace.rawValue,
               let grant = clip.bridgedExpiresAtMs {
                let expiry = Date(timeIntervalSince1970: Double(grant) / 1000)
                return min(expiry, clip.expiresAt ?? expiry)
            }
            return clip.expiresAt
        }.min()
    }

    public func discardExpired() {
        let now = Date()
        items = items.filter { isVisible($0, at: now) }
        reconcileSelection()
    }

    private func reconcileSelection() {
        let valid = Set(visibleClips.map(\.id))
        selectedClipIds.removeAll { !valid.contains($0) }
    }

    private func clearResults() {
        queryGeneration += 1
        items = []
        nextCursor = nil
        hasMore = false
        deviceHits = []
        remoteHits = []
        totalHits = 0
        tabHits = 0
        pinnedHits = 0
        teamHits = 0
        remoteHitTotal = 0
        clearSelection()
    }

    public func hitCount(forDeviceId deviceId: String) -> Int {
        let lower = deviceId.lowercased()
        if let hit = deviceHits.first(where: { $0.deviceId.lowercased() == lower }) {
            return hit.hitCount
        }
        if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return 0
        }
        if let personal = personalDevices.first(where: { $0.deviceId.lowercased() == lower }) {
            return personal.totalClips
        }
        if let team = teamDevices.first(where: { $0.deviceId.lowercased() == lower }) {
            return team.inboxItemCount
        }
        return 0
    }

    public var allTabBadgeCount: Int {
        if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || typeFilter != .all {
            return totalHits
        }
        return max(totalHits, totalPersonalClips)
    }

    public var pinnedTabBadgeCount: Int {
        if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || typeFilter != .all {
            return pinnedHits
        }
        return max(pinnedHits, pinnedCount)
    }

    public var teamTabBadgeCount: Int {
        if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return teamHits
        }
        return unreadTeamInboxCount > 0 ? unreadTeamInboxCount : teamHits
    }

    public var overflowDeviceCount: Int {
        hiddenDeviceTabs.count + zeroClipDevices.count + archivedDevices.count
    }

    public func cancelPendingTasks() {
        debounceTask?.cancel()
        debounceTask = nil
    }

    // MARK: - Initial Load & Refresh

    public func loadInitialIfNeeded() async {
        guard !hasLoadedOnce else { return }
        await refreshAll(applyDefaultTab: true)
    }

    public func refreshAll(applyDefaultTab: Bool = false) async {
        guard !changingSpace else { return }
        stateGeneration += 1
        let generation = stateGeneration
        queryGeneration += 1
        if hasLoadedOnce {
            isRefreshing = true
        } else {
            isLoading = true
        }
        errorMessage = nil

        defer {
            if generation == stateGeneration {
                isLoading = false
                isRefreshing = false
            }
        }

        do {
            let rawState = try await requester("shelf.state", [:])
            guard stateGeneration == generation else { return }
            let state = try ShelfCodec.decode(ShelfStateResponse.self, from: rawState)

            // Fetch `teams.list` best-effort so team member devices merge cleanly with real hex IDs.
            let teamsResponse: ShelfTeamsListResponse?
            if let rawTeams = try? await requester("teams.list", [:]) {
                teamsResponse = try? ShelfCodec.decode(ShelfTeamsListResponse.self, from: rawTeams)
            } else {
                teamsResponse = nil
            }
            guard stateGeneration == generation else { return }
            if spaces != state.spaces {
                recentRemoval = nil
                clearResults()
            }
            applyState(state, teamsList: teamsResponse, applyDefaultTab: applyDefaultTab && !hasLoadedOnce && !startPinned)
            hasLoadedOnce = true
            await runQuery(cursor: nil, append: false)
        } catch {
            // Keep the last clips on screen. An empty shelf would say they are gone.
            guard stateGeneration == generation else { return }
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Tab & Filter Selection

    public func selectTab(_ tab: String) async {
        guard tab != activeTab else { return }
        if tab != "all" && tab != "pinned" && tab != "team"
            && spacesEnabled && effectiveSpace == .personal
            && teamDevices.contains(where: { $0.deviceId.caseInsensitiveCompare(tab) == .orderedSame }) {
            noticeMessage = "Team device tabs are available in Work, or when both spaces show."
            return
        }
        clearResults()
        activeTab = tab
        if tab == "all" { activeTabKind = .all }
        else if tab == "pinned" { activeTabKind = .pinned }
        else if tab == "team" { activeTabKind = .team }
        else if teamDevices.contains(where: { $0.deviceId.caseInsensitiveCompare(tab) == .orderedSame }) {
            activeTabKind = .teamDevice
        } else {
            activeTabKind = .personalDevice
        }
        await runQuery(cursor: nil, append: false)
    }

    public func setTypeFilter(_ next: ShelfTypeFilter) async {
        guard next != typeFilter else { return }
        clearResults()
        typeFilter = next
        await runQuery(cursor: nil, append: false)
    }

    public func updateSearchQuery(_ nextQuery: String) {
        query = nextQuery
        debounceTask?.cancel()
        if nextQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            debounceTask = Task { [weak self] in
                await self?.runQuery(cursor: nil, append: false)
            }
            return
        }
        let delay = searchDebounceNanoseconds
        debounceTask = Task { [weak self] in
            if delay > 0 {
                try? await Task.sleep(nanoseconds: delay)
            }
            guard !Task.isCancelled else { return }
            await self?.runQuery(cursor: nil, append: false)
        }
    }

    public func submitSearchImmediately() async {
        debounceTask?.cancel()
        debounceTask = nil
        await runQuery(cursor: nil, append: false)
    }

    public func clearSearchAndFilters() async {
        debounceTask?.cancel()
        debounceTask = nil
        clearResults()
        query = ""
        typeFilter = .all
        await runQuery(cursor: nil, append: false)
    }

    public func refreshHitCounts() async {
        let generation = queryGeneration
        var args: [String: Any] = [
            "query": query,
            "type_filter": typeFilter.rawValue,
        ]
        if spacesEnabled {
            args["space_scope"] = effectiveSpace.rawValue
        }
        if activeTabKind == .personalDevice {
            args["exclude_device_id"] = activeTab
        }
        do {
            let raw = try await requester("shelf.hits", args)
            guard generation == queryGeneration else { return }
            let resp = try ShelfCodec.decode(ShelfHitsResponse.self, from: raw)
            totalHits = resp.totalHits
            pinnedHits = resp.pinnedHits
            teamHits = resp.teamHits
            if activeTabKind == .personalDevice {
                remoteHits = resp.hits.filter { $0.hitCount > 0 }
                remoteHitTotal = remoteHits.reduce(0) { $0 + $1.hitCount }
            } else {
                deviceHits = resp.hits
            }
        } catch {
            // Keep last valid counts on transient hit refresh failure.
        }
    }

    public func loadMore() async {
        guard hasMore, let cursor = nextCursor, !isLoadingMore, !isRefreshing, !isLoading else { return }
        isLoadingMore = true
        defer { isLoadingMore = false }
        await runQuery(cursor: cursor, append: true)
    }

    public func runQuery(cursor: String? = nil, append: Bool = false) async {
        queryGeneration += 1
        let generation = queryGeneration
        guard !changingSpace else { return }
        guard !isTeamSurfaceActive else {
            clearResults()
            errorMessage = nil
            return
        }
        let args = ShelfCodec.queryArgs(
            tab: activeTab,
            query: query,
            typeFilter: typeFilter,
            spaceScope: spacesEnabled ? effectiveSpace : nil,
            pinnedOnly: activeTab == "pinned",
            limit: 80,
            cursor: cursor,
            includeHits: true
        )

        do {
            let raw = try await requester("shelf.query", args)
            guard generation == queryGeneration else { return }
            let resp = try ShelfCodec.decode(ShelfQueryResponse.self, from: raw)
            guard resp.spacesEnabled == spacesEnabled, resp.workSafe == workSafe,
                  !spacesEnabled || resp.effectiveSpace == effectiveSpace else {
                clearResults()
                errorMessage = "Space changed. Refresh Quick Shelf."
                return
            }
            activeTabKind = resp.tabKind
            if append {
                var existingIds = Set(items.map(\.id))
                let additions = resp.items.filter { existingIds.insert($0.id).inserted && isVisible($0) }
                items.append(contentsOf: additions)
            } else {
                items = resp.items.filter { isVisible($0) }
            }
            nextCursor = resp.nextCursor
            hasMore = resp.hasMore
            totalHits = resp.totalHits
            tabHits = resp.tabHits
            pinnedHits = resp.pinnedHits
            teamHits = resp.teamHits
            deviceHits = resp.deviceHits
            remoteHits = resp.remoteHits
            remoteHitTotal = resp.remoteHitTotal
            errorMessage = nil

            reconcileSelection()
        } catch {
            guard generation == queryGeneration else { return }
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Selection

    public func toggleSelection(clipId: String) {
        if let idx = selectedClipIds.firstIndex(of: clipId) {
            selectedClipIds.remove(at: idx)
        } else {
            selectedClipIds.append(clipId)
        }
    }

    public func clearSelection() {
        selectedClipIds.removeAll()
        isSelectionMode = false
    }

    // MARK: - Spaces Scope & Visibility Ops

    public func refreshSpaces() async {
        await refreshAll()
    }

    public func setSpaceScope(_ scope: ShelfSpaceScope) async {
        if spacesEnabled && workSafe && scope != .work {
            noticeMessage = QuickShelfError.workSafeLocked.errorDescription
            return
        }
        await changeSpace(["active_scope": scope.rawValue])
    }

    public func cycleSpaceScope() async {
        guard spacesEnabled else { return }
        if workSafe {
            noticeMessage = QuickShelfError.workSafeLocked.errorDescription
            return
        }
        await setSpaceScope(effectiveSpace.nextInCycle)
    }

    public func setWorkSafe(_ enabled: Bool, activeScope: ShelfSpaceScope? = nil) async {
        var args: [String: Any] = ["work_safe": enabled]
        if let activeScope {
            args["active_scope"] = activeScope.rawValue
        }
        await changeSpace(args)
        if workSafe == enabled {
            noticeMessage = enabled ? "Work Safe enabled" : "Work Safe off"
        }
    }

    public func setUnlockCheck(_ required: Bool) async {
        await changeSpace(["require_biometric_personal_unlock": required])
    }

    public func setSpacesEnabled(_ enabled: Bool) async {
        await changeSpace(["enabled": enabled])
    }

    public func setDeviceSpaceRole(deviceId: String, role: ShelfDeviceSpaceRole) async {
        await changeSpace(["device_id": deviceId, "device_role": role.rawValue])
    }

    private func changeSpace(_ args: [String: Any]) async {
        guard !changingSpace else { return }
        changingSpace = true
        stateGeneration += 1
        clearResults()
        recentRemoval = nil
        var failure: String?
        do {
            _ = try await requester("shelf.spaces.set", args)
        } catch {
            failure = error.localizedDescription
        }
        changingSpace = false
        // Refresh even after a partial update. Never reapply a cached scope.
        await refreshAll()
        if let failure { errorMessage = failure }
    }

    // MARK: - Tab Preferences Ops

    public func reloadPreferences() async {
        do {
            let raw = try await requester("shelf.prefs.get", [:])
            prefs = try ShelfCodec.decode(ShelfPrefs.self, from: raw)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func togglePinDeviceTab(deviceId: String, currentlyPinned: Bool) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        let args = ShelfCodec.setDevicePrefArgs(
            deviceId: deviceId,
            isPinnedTab: !currentlyPinned
        )
        do {
            let raw = try await requester("shelf.prefs.set_device", args)
            let resp = try ShelfCodec.decode(ShelfPrefsSetDeviceResponse.self, from: raw)
            prefs = resp.prefs
            noticeMessage = currentlyPinned ? "Unpinned device tab" : "Pinned device tab"
            await refreshAll(applyDefaultTab: false)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func setDeviceTabHidden(deviceId: String, hidden: Bool) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        let args = ShelfCodec.setDevicePrefArgs(
            deviceId: deviceId,
            isHidden: hidden
        )
        do {
            let raw = try await requester("shelf.prefs.set_device", args)
            let resp = try ShelfCodec.decode(ShelfPrefsSetDeviceResponse.self, from: raw)
            prefs = resp.prefs
            if hidden && activeTab.caseInsensitiveCompare(deviceId) == .orderedSame {
                activeTab = "all"
                activeTabKind = .all
            }
            noticeMessage = hidden ? "Device tab hidden" : "Device tab shown"
            await refreshAll(applyDefaultTab: false)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func renameDeviceTab(deviceId: String, alias: String?, isSelf: Bool) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        let cleaned = alias?.trimmingCharacters(in: .whitespacesAndNewlines)
        let patch: ShelfFieldPatch<String> = (cleaned?.isEmpty == false) ? .set(cleaned!) : .clear
        let args = ShelfCodec.setDevicePrefArgs(
            deviceId: deviceId,
            localAlias: patch,
            renameSelf: isSelf ? true : nil
        )
        do {
            let raw = try await requester("shelf.prefs.set_device", args)
            let resp = try ShelfCodec.decode(ShelfPrefsSetDeviceResponse.self, from: raw)
            prefs = resp.prefs
            noticeMessage = (cleaned?.isEmpty == false) ? "Renamed tab to \(cleaned!)" : "Reset tab name"
            await refreshAll(applyDefaultTab: false)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func setDeviceTint(deviceId: String, colorSlot: Int) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        let args = ShelfCodec.setDevicePrefArgs(
            deviceId: deviceId,
            colorSlot: .set(colorSlot)
        )
        do {
            let raw = try await requester("shelf.prefs.set_device", args)
            let resp = try ShelfCodec.decode(ShelfPrefsSetDeviceResponse.self, from: raw)
            prefs = resp.prefs
            await refreshAll(applyDefaultTab: false)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func setDefaultTab(_ tab: String) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        do {
            let raw = try await requester("shelf.prefs.save", ["default_tab": tab])
            let resp = try ShelfCodec.decode(ShelfPrefsSaveResponse.self, from: raw)
            prefs = resp.prefs
            noticeMessage = "Default tab updated"
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func saveTabOrder(_ orderedDeviceIds: [String], hiddenDeviceIds: [String]? = nil) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        var args: [String: Any] = ["tab_order": orderedDeviceIds]
        if let hiddenDeviceIds {
            args["hidden_device_ids"] = hiddenDeviceIds
        }
        do {
            let raw = try await requester("shelf.prefs.save", args)
            let resp = try ShelfCodec.decode(ShelfPrefsSaveResponse.self, from: raw)
            prefs = resp.prefs
            await refreshAll(applyDefaultTab: false)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    public func moveVisibleTab(from source: IndexSet, to destination: Int) async {
        var ids = visibleDeviceTabs.map(\.deviceId)
        moveElements(&ids, from: source, to: destination)
        await saveTabOrder(ids)
    }

    public func moveTab(deviceId: String, direction: Int) async {
        var ids = visibleDeviceTabs.map(\.deviceId)
        guard let currentIndex = ids.firstIndex(where: { $0.caseInsensitiveCompare(deviceId) == .orderedSame }) else {
            return
        }
        let targetIndex = max(0, min(ids.count - 1, currentIndex + direction))
        guard targetIndex != currentIndex else { return }
        let moved = ids.remove(at: currentIndex)
        ids.insert(moved, at: targetIndex)
        await saveTabOrder(ids)
    }

    public func resetPreferences(deviceId: String? = nil) async {
        isSavingPrefs = true
        defer { isSavingPrefs = false }
        var args: [String: Any] = [:]
        if let deviceId {
            args["device_id"] = deviceId
        }
        do {
            let raw = try await requester("shelf.prefs.reset", args)
            let resp = try ShelfCodec.decode(ShelfPrefsResetResponse.self, from: raw)
            prefs = resp.prefs
            if deviceId == nil {
                activeTab = resp.prefs.defaultTab
                activeTabKind = .all
            }
            noticeMessage = deviceId == nil ? "Tab preferences reset" : "Device preferences reset"
            await refreshAll(applyDefaultTab: false)
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    // MARK: - Pin, Copy & Clip Action Ops

    @discardableResult
    public func toggleClipPin(_ clip: ShelfClip) async -> ShelfClipPinResponse? {
        guard isVisible(clip) else { return nil }
        do {
            let raw = try await requester("shelf.clip.pin", [
                "item_id": clip.id,
                "pinned": !clip.isPinned,
            ])
            let resp = try ShelfCodec.decode(ShelfClipPinResponse.self, from: raw)
            pinnedCount = resp.pinnedCount
            if let idx = items.firstIndex(where: { $0.id == clip.id }) {
                items[idx].isPinned = resp.pinned
            }
            noticeMessage = resp.pinned ? "Pinned clip" : "Unpinned clip"
            await runQuery(cursor: nil, append: false)
            return resp
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    @discardableResult
    public func setBatchPin(itemIds: [String], pinned: Bool) async -> ShelfClipPinResponse? {
        guard !itemIds.isEmpty else { return nil }
        do {
            let raw = try await requester("shelf.clip.pin", [
                "item_ids": itemIds,
                "pinned": pinned,
            ])
            let resp = try ShelfCodec.decode(ShelfClipPinResponse.self, from: raw)
            pinnedCount = resp.pinnedCount
            noticeMessage = pinned
                ? "Pinned \(resp.updatedIds.count) clip\(resp.updatedIds.count == 1 ? "" : "s")"
                : "Unpinned \(resp.updatedIds.count) clip\(resp.updatedIds.count == 1 ? "" : "s")"
            clearSelection()
            await runQuery(cursor: nil, append: false)
            return resp
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    @discardableResult
    public func copyClip(
        _ clip: ShelfClip,
        mode: ShelfCopyMode = .default,
        promote: Bool = true,
        burnOtp: Bool = false
    ) async -> ShelfClipCopyResponse? {
        guard isVisible(clip) else {
            errorMessage = "Clip unavailable in this space"
            return nil
        }
        let originalSpace = spaces
        do {
            let raw = try await requester("shelf.clip.copy", [
                "item_id": clip.id,
                "mode": mode.rawValue,
                "promote": promote,
                "burn_otp": burnOtp,
            ])
            try Task.checkCancellation()
            let resp = try ShelfCodec.decode(ShelfClipCopyResponse.self, from: raw)
            guard resp.copied, resp.itemId == clip.id, originalSpace == spaces, isVisible(clip) else {
                errorMessage = "Clip unavailable in this space"
                return nil
            }
            return resp
        } catch is CancellationError {
            return nil
        } catch {
            guard !Task.isCancelled else { return nil }
            errorMessage = error.localizedDescription
            return nil
        }
    }

    // The writer owns the OS transaction. A failed write must leave the OTP available.
    @discardableResult
    public func copyToClipboard(
        _ clip: ShelfClip,
        mode: ShelfCopyMode,
        burnOtp: Bool,
        write: @MainActor (ShelfClipCopyResponse) async -> Bool
    ) async -> Bool {
        guard copying.insert(clip.id).inserted else { return false }
        defer { copying.remove(clip.id) }
        let burn = clip.isOtp && burnOtp
        guard let response = await copyClip(clip, mode: mode, promote: !burn && !clip.isAttachment, burnOtp: burn),
              !Task.isCancelled, isVisible(clip) else { return false }
        guard await write(response) else {
            if Task.isCancelled { return false }
            errorMessage = "Could not write to the clipboard"
            return false
        }
        if burn {
            // Once the code is on the clipboard, deletion must survive a newer copy.
            let burnTask = Task { await self.performClipAction(.burnOtp, itemId: clip.id) }
            guard let result = await burnTask.value,
                  result.ok && (result.affectedCount > 0 || clip.burningKeepsClip) else {
                errorMessage = "Code copied, but it couldn’t be deleted"
                return false
            }
            noticeMessage = clip.burningKeepsClip
                ? "Code copied. The clip stays in your history." : "Code copied and deleted"
        } else if response.promoted && !Task.isCancelled {
            await runQuery()
        }
        return true
    }

    @discardableResult
    public func performClipAction(
        _ action: ShelfClipActionKind,
        itemId: String? = nil,
        itemIds: [String]? = nil,
        localOnly: Bool? = nil,
        peerDeviceId: String? = nil,
        suppressSender: Bool? = nil,
        spaceId: ShelfSpaceId? = nil,
        ttlSecs: UInt64? = nil,
        tags: [String]? = nil,
        text: String? = nil,
        html: String? = nil
    ) async -> ShelfClipActionResponse? {
        guard !changingSpace else { return nil }
        if (action == .moveSpace || action == .bridgeSpace) && (!spacesEnabled || workSafe) {
            errorMessage = "Turn on Spaces and turn off Work Safe to move clips or share them once"
            return nil
        }
        var args: [String: Any] = ["action": action.rawValue]
        if let itemId { args["item_id"] = itemId }
        if let itemIds { args["item_ids"] = itemIds }
        if let localOnly { args["local_only"] = localOnly }
        if let peerDeviceId { args["peer_device_id"] = peerDeviceId }
        if let suppressSender { args["suppress_sender"] = suppressSender }
        if let spaceId { args["space_id"] = spaceId.rawValue }
        if let ttlSecs { args["ttl_secs"] = Int(clamping: ttlSecs) }
        if let tags { args["tags"] = tags }
        if let text { args["text"] = text }
        if let html { args["html"] = html }

        do {
            let resp: ShelfClipActionResponse
            switch action {
            case .delete:
                let ids = itemIds ?? itemId.map { [$0] } ?? []
                let scope = effectiveSpace
                let result = try await ClipRemoval.delete(
                    ids: ids, localOnly: localOnly ?? false, scope: scope.rawValue, using: requester
                )
                resp = result.response
                let deletedSet = Set(resp.itemIds)
                guard !deletedSet.isEmpty, !changingSpace, effectiveSpace == scope else { return resp }
                recentRemoval = nil
                if deletedSet.count == 1, let id = deletedSet.first,
                   let receipt = result.removals[id], let clip = items.first(where: { $0.id == id }) {
                    recentRemoval = (clip, receipt)
                }
                items.removeAll { deletedSet.contains($0.id) }
                selectedClipIds.removeAll { deletedSet.contains($0) }
                noticeMessage = deletedSet.count > 1 ? "Removed \(deletedSet.count) clips" : "Clip removed"
            case .restore:
                guard let receipt = recentRemoval?.receipt, receipt.id == itemId else { return nil }
                resp = try await receipt.undo(using: requester)
                // Even a superseded Undo may have restored a row. Refresh without
                // replacing the banner or feedback for a more recent deletion.
                if recentRemoval?.receipt === receipt {
                    recentRemoval = nil
                    if resp.affectedCount == 1 {
                        noticeMessage = "Clip restored"
                    } else {
                        undoWarning = "Undo unavailable. This clip changed or expired."
                    }
                }
            default:
                let raw = try await requester("shelf.clip.action", args)
                resp = try ShelfCodec.decode(ShelfClipActionResponse.self, from: raw)
            }

            switch action {
            case .delete, .restore:
                break
            case .keepOffline:
                if let itemId, let idx = items.firstIndex(where: { $0.id == itemId }) {
                    items[idx].keptOffline = true
                }
                noticeMessage = "Kept offline"
            case .syncToPeer:
                let confirmed = resp.confirmedCount ?? resp.affectedCount
                let syncedIDs = Set(resp.itemIds.isEmpty ? (itemIds ?? itemId.map { [$0] } ?? []) : resp.itemIds)
                let includesAttachment = items.contains { clip in
                    syncedIDs.contains(clip.id) && (clip.primaryType == "Image" || clip.primaryType == "File")
                }
                if confirmed == 0 {
                    noticeMessage = "Waiting for device to confirm clipboard history sync"
                } else if includesAttachment {
                    noticeMessage = "Synced clipboard history for \(confirmed) clip\(confirmed == 1 ? "" : "s")"
                } else {
                    noticeMessage = "Synced \(confirmed) clip\(confirmed == 1 ? "" : "s") to device"
                }
            case .burnOtp:
                if resp.ok, items.contains(where: { $0.id == itemId && $0.burningKeepsClip }) {
                    noticeMessage = "Code marked as used. The clip stays in your history."
                    return resp
                }
                guard resp.ok && resp.affectedCount > 0 else { return resp }
                if let itemId {
                    items.removeAll { $0.id == itemId }
                }
                noticeMessage = "Verification code deleted"
            case .dismissOtp:
                if let itemId {
                    items.removeAll { $0.id == itemId }
                }
                noticeMessage = suppressSender == true ? "Dismissed & muted sender" : "Dismissed code"
            case .moveSpace:
                if let spaceId {
                    noticeMessage = "Moved to \(spaceId.title)"
                }
            case .bridgeSpace:
                if let spaceId {
                    let mins = max(1, Int((ttlSecs ?? 900) / 60))
                    noticeMessage = "Shared once with \(spaceId.title) for \(mins) min"
                }
            case .setTags, .editText:
                noticeMessage = "Clip updated"
            }

            await runQuery(cursor: nil, append: false)
            return resp
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    public func dismissUndoBanner() {
        recentRemoval = nil
    }

    // MARK: - Internal Helpers

    private func applyState(
        _ state: ShelfStateResponse,
        teamsList: ShelfTeamsListResponse?,
        applyDefaultTab: Bool
    ) {
        localDeviceId = state.localDeviceId
        personalDevices = state.devices
        zeroClipDevices = state.zeroClipDevices
        archivedDevices = state.archivedDevices
        activeTeamCirclesCount = state.activeTeamCirclesCount
        unreadTeamInboxCount = state.unreadTeamInboxCount
        pinnedCount = state.pinnedCount
        totalPersonalClips = state.totalPersonalClips
        spaces = state.spaces
        prefs = state.prefs

        let personalIds = Set(
            (state.devices + state.zeroClipDevices + state.archivedDevices).map { $0.deviceId.lowercased() }
        )
        teamDevices = ShelfDeviceMerger.mergeTeamDevices(
            fromState: state.teamDevices,
            teamsList: teamsList,
            personalDeviceIds: personalIds,
            localDeviceId: state.localDeviceId,
            prefs: state.prefs,
            spacesEnabled: state.spacesEnabled,
            effectiveSpace: state.effectiveSpace
        )

        if applyDefaultTab {
            let candidate = state.prefs.defaultTab.trimmingCharacters(in: .whitespacesAndNewlines)
            if isTabAvailable(candidate) {
                activeTab = candidate
            } else {
                activeTab = "all"
            }
            activeTabKind = resolvedTabKind(for: activeTab)
        } else if !isTabAvailable(activeTab) {
            activeTab = "all"
            activeTabKind = .all
        }
    }

    private func resolvedTabKind(for tab: String) -> ShelfQueryTabKind {
        if tab == "all" { return .all }
        if tab == "pinned" { return .pinned }
        if tab == "team" { return .team }
        if teamDevices.contains(where: { $0.deviceId.caseInsensitiveCompare(tab) == .orderedSame }) {
            return .teamDevice
        }
        return .personalDevice
    }

    private func isTabAvailable(_ tab: String) -> Bool {
        if tab == "all" || tab == "pinned" { return true }
        if tab == "team" { return showTeamTab }
        let lower = tab.lowercased()
        if visibleDeviceTabs.contains(where: { $0.deviceId.lowercased() == lower }) { return true }
        if zeroClipDevices.contains(where: { $0.deviceId.lowercased() == lower }) { return true }
        if archivedDevices.contains(where: { $0.deviceId.lowercased() == lower }) { return true }
        return false
    }

    private func sortDescriptors(_ list: [ShelfTabDescriptor]) -> [ShelfTabDescriptor] {
        let rankById = Dictionary(uniqueKeysWithValues: prefs.tabOrder.enumerated().map { ($1.lowercased(), $0) })
        return list.sorted { lhs, rhs in
            if lhs.isPinnedTab != rhs.isPinnedTab { return lhs.isPinnedTab }
            if lhs.isPinnedTab && rhs.isPinnedTab {
                let lp = lhs.pinOrder ?? UInt32.max
                let rp = rhs.pinOrder ?? UInt32.max
                if lp != rp { return lp < rp }
            }
            let lr = lhs.orderIndex.map(Int.init) ?? rankById[lhs.deviceId.lowercased()]
            let rr = rhs.orderIndex.map(Int.init) ?? rankById[rhs.deviceId.lowercased()]
            if let lr, let rr, lr != rr { return lr < rr }
            if lr != nil && rr == nil { return true }
            if lr == nil && rr != nil { return false }
            if lhs.isSelf != rhs.isSelf { return lhs.isSelf }
            if lhs.isTeam != rhs.isTeam { return !lhs.isTeam }
            if lhs.online != rhs.online { return lhs.online }
            if lhs.totalClips != rhs.totalClips { return lhs.totalClips > rhs.totalClips }
            return lhs.displayName.localizedCaseInsensitiveCompare(rhs.displayName) == .orderedAscending
        }
    }

    private func moveElements<T>(_ array: inout [T], from source: IndexSet, to destination: Int) {
        let moving = source.sorted().map { array[$0] }
        let removedBeforeDestination = source.filter { $0 < destination }.count
        for index in source.sorted(by: >) {
            array.remove(at: index)
        }
        let insertIndex = max(0, min(array.count, destination - removedBeforeDestination))
        array.insert(contentsOf: moving, at: insertIndex)
    }
}
