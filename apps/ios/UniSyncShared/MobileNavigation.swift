import Foundation

enum DockTab: String, CaseIterable, Identifiable {
    case clips = "Clips", codes = "Codes", transfers = "Transfers", settings = "Settings"
    var id: Self { self }
    var symbol: String {
        switch self {
        case .clips: "doc.on.clipboard"
        case .codes: "key"
        case .transfers: "arrow.left.arrow.right"
        case .settings: "gearshape"
        }
    }
}

struct DockNavigation {
    enum Panel: String, Identifiable {
        case shelf, circle
        var id: Self { self }
    }
    var tab = DockTab.clips
    var panel: Panel?

    /// Opens More for a clear upward pull. Sideways and short drags do nothing.
    mutating func pullUp(_ translation: CGSize) {
        if translation.height <= -32, abs(translation.width) < -translation.height / 2 { panel = .shelf }
    }

    mutating func open(_ destination: Panel) { panel = destination }
}

enum TimelineSide: String, CaseIterable {
    case left = "Left", right = "Right"
    static let key = "clipboard.timelineSide"
}

struct EdgeTimelineState {
    var scrolling = false
    var scrubbing = false
    private(set) var lastMotion: ContinuousClock.Instant?

    mutating func moved(at date: ContinuousClock.Instant = .now) { lastMotion = date }
    func visible(at date: ContinuousClock.Instant) -> Bool {
        scrolling || scrubbing || lastMotion.map { date < $0 + .seconds(1) } == true
    }
    static func index(fraction: CGFloat, count: Int) -> Int? {
        guard count > 0, fraction.isFinite else { return nil }
        return Int((min(1, max(0, fraction)) * CGFloat(count - 1)).rounded())
    }
}

struct ClipDrag: Equatable {
    enum Target: Hashable { case queue, device(String) }
    let ids: [UUID]
    var location: CGPoint

    init?(source: UUID, selection: [UUID], location: CGPoint) {
        guard selection.contains(source) else { return nil }
        ids = selection
        self.location = location
    }

    func target(in frames: [Target: CGRect]) -> Target? {
        frames.first { $0.value.contains(location) }?.key
    }
}

enum IOSSetting: CaseIterable {
    case appearance, device, computers, clipboard, privacy, codes, shortcuts, storage, relay, updates, about

    /// An App Store build is updated by the App Store, so it is compiled with `UNISYNC_APP_STORE`.
    static var available: [IOSSetting] {
        #if UNISYNC_APP_STORE
        allCases.filter { $0 != .updates }
        #else
        allCases
        #endif
    }

    /// Typed into the Settings search so only the verification codes section shows.
    static let codesSearch = "Verification codes"

    private var keywords: String {
        switch self {
        case .appearance: "Appearance theme system dark light paper graphite accent colour color edge timeline left right " + UniSyncTokens.accentLabels.values.joined(separator: " ")
        case .device: "Device name rename"
        case .computers: "Paired computers remote Mac Windows PC Linux startup hotkeys sync policy automatic clips login permissions display session hotkey presets"
        case .clipboard: "Clipboard & sync automatic download size limit circle rule text links attachments Unlimited MB custom history only off paste incoming"
        case .privacy: "Spaces & privacy visible spaces work safe local-only deletes fetch link titles arrival banners background arrival notifications encryption E2EE keys iCloud backups"
        case .codes: "Verification codes & email OTP mask hide show burn delete after paste expiration rules IMAP SMS share shortcuts sender mail autofill auto-fill expiry"
        case .shortcuts: "Shortcuts automation Share Extension background transfer grace shared storage capture automation"
        case .storage: "Storage transfers encrypted backup restore Retention Vault Passphrase archive export cache disk"
        case .relay: "Custom relay server URL token"
        case .updates: "Software updates version release notes"
        case .about: "About UniSync source code support license privacy"
        }
    }

    func matches(_ query: String, hostnames: [String] = []) -> Bool {
        let terms = self == .computers ? keywords + " " + hostnames.joined(separator: " ") : keywords
        return query.split(whereSeparator: \.isWhitespace).allSatisfy { terms.localizedCaseInsensitiveContains(String($0)) }
    }
}
