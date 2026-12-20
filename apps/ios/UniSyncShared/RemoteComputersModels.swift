import Foundation

enum ComputerPlatform: String, Decodable {
    case macos, windows, linux, unknown

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: value) ?? .unknown
    }

    var badge: String {
        switch self {
        case .macos: "On Mac"
        case .windows: "On PC"
        case .linux: "On Linux"
        case .unknown: "On computer"
        }
    }
}

struct ComputerSnapshot: Decodable {
    enum Session: String, Decodable {
        case native, x11, wayland, unknown
        init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer().decode(String?.self)
            self = value.flatMap(Self.init(rawValue:)) ?? .unknown
        }

        var label: String { self == .x11 ? "X11" : rawValue.capitalized }
    }
    struct LocalStatus: Decodable {
        let capability: String
        let enabled: Bool?
        var title: String {
            switch capability {
            case "os_accessibility": "Accessibility"
            case "mcp_server_auth": "MCP server access"
            case "script_plugin_approval": "Scripts and plug-ins"
            case "quick_save_folder": "Quick Save folder"
            case "backup_passphrase": "Backup passphrase"
            case "os_permissions": "OS permissions"
            default: capability.replacingOccurrences(of: "_", with: " ").capitalized
            }
        }
    }
    let host_device_id, host_name: String
    let platform: ComputerPlatform
    let display_session: Session?
    let online, authorized: Bool
    let last_seen_ms: Int64
    let granted_scopes: Set<String>
    let startup_enabled, work_safe, auto_sync: Bool?
    let hotkey_preset: String?
    let available_hotkey_presets: [String]
    let incoming_mode: ClipboardDownloadMode?
    let limit_bytes: UInt64?
    let local_only_statuses: [LocalStatus]

    var selectableHotkeyPresets: [String] {
        granted_scopes.contains("hotkeys") ? available_hotkey_presets : []
    }

    var selectedHotkeyPreset: String? {
        guard let hotkey_preset, selectableHotkeyPresets.contains(hotkey_preset) else { return nil }
        return hotkey_preset
    }
}

// An explicit null still means an unknown session. Older hosts omit the field entirely.
private extension KeyedDecodingContainer {
    func decodeIfPresent(_ type: ComputerSnapshot.Session.Type, forKey key: Key) throws -> ComputerSnapshot.Session? {
        guard contains(key) else { return nil }
        return try decode(type, forKey: key)
    }
}

// Local-only capabilities and diagnostics deliberately have no representation here.
enum ComputerChange {
    case startup(Bool), workSafe(Bool), automatic(Bool), hotkey(String)
    case incoming(ClipboardDownloadMode, UInt64)

    var scope: String {
        switch self {
        case .startup: "startup"
        case .workSafe: "work_safe"
        case .hotkey: "hotkeys"
        case .automatic, .incoming: "sync_policy"
        }
    }

    func arguments(for host: RemoteComputer) -> [String: Any]? {
        guard host.canEdit, let snapshot = host.validSnapshot,
              snapshot.granted_scopes.contains(scope) else { return nil }
        let action: String
        let value: Any
        switch self {
        case .startup(let flag) where snapshot.startup_enabled != nil:
            action = "set_startup"; value = flag
        case .workSafe(let flag) where snapshot.work_safe != nil:
            action = "set_work_safe"; value = flag
        case .automatic(let flag) where snapshot.auto_sync != nil:
            action = "set_auto_sync"; value = flag
        case .hotkey(let preset) where snapshot.selectableHotkeyPresets.contains(preset):
            action = "set_hotkey_preset"; value = preset
        case .incoming(let mode, let bytes) where snapshot.incoming_mode != nil:
            let policy = ClipboardDownloadPolicy(mode: mode, limitBytes: bytes).normalized
            guard policy.isValid else { return nil }
            action = "set_incoming_policy"
            value = ["mode": mode.rawValue, "limit_bytes": policy.limitBytes] as [String: Any]
        default: return nil
        }
        return ["device_id": host.id, "action": action, "value": value]
    }
}

struct RemoteComputer: Decodable, Identifiable {
    struct ListResponse: Decodable { let hosts: [RemoteComputer] }
    struct Response: Decodable {
        let request_id, message: String?
        let host_device_id, status: String
        let snapshot: ComputerSnapshot?
    }

    let device_id, host_name: String
    let platform: ComputerPlatform
    var online, authorized: Bool
    let last_seen_ms: Int64?
    private(set) var snapshot: ComputerSnapshot?
    var id: String { device_id }
    var lastSeenDate: Date? {
        guard let ms = validSnapshot?.last_seen_ms ?? last_seen_ms, ms > 0 else { return nil }
        return Date(timeIntervalSince1970: Double(ms) / 1000)
    }
    var validSnapshot: ComputerSnapshot? {
        guard snapshot?.host_device_id == id, snapshot?.platform == platform else { return nil }
        return snapshot
    }
    var canEdit: Bool {
        platform != .unknown && online && authorized && validSnapshot?.online == true && validSnapshot?.authorized == true
    }

    @discardableResult
    mutating func accept(_ response: Response) -> Bool {
        guard response.host_device_id == id else { return false }
        if response.status == "host_offline" { online = false }
        if ["unauthorized", "team_peer_forbidden", "local_approval_required"].contains(response.status) {
            authorized = false
        }
        guard response.status == "confirmed", response.request_id?.isEmpty == false,
              let fresh = response.snapshot, fresh.host_device_id == id, fresh.platform == platform,
              fresh.last_seen_ms >= (validSnapshot?.last_seen_ms ?? 0) else { return false }
        snapshot = fresh
        online = fresh.online
        authorized = fresh.authorized
        return true
    }
}
