import SwiftUI

extension Color {
    init(hex: String) {
        let trimmed = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        let value = UInt64(trimmed, radix: 16) ?? 0
        let hasAlpha = trimmed.count == 8
        let rgb = hasAlpha ? value >> 8 : value
        self.init(
            .sRGB,
            red: Double((rgb >> 16) & 255) / 255,
            green: Double((rgb >> 8) & 255) / 255,
            blue: Double(rgb & 255) / 255,
            opacity: hasAlpha ? Double(value & 255) / 255 : 1
        )
    }
}

/// UniSync Design System v2.0 ("Encrypted Precision") token registry synced 1:1 with `design/tokens.json`.
enum UniSyncTokens {
    /// Obsidian Monochrome dark palette (`color.dark`).
    static let dark: [String: String] = [
        "surface.sunken": "#090B0E",
        "surface.canvas": "#0B0D12",
        "surface.base": "#0F1115",
        "surface.recess": "#13161D",
        "surface.raised": "#151820",
        "surface.overlay": "#1C2029",
        "surface.floating": "#222733",
        "border.subtle": "#1E222B",
        "border.default": "#2A303C",
        "border.strong": "#3A4252",
        "text.primary": "#F4F6FA",
        "text.secondary": "#A4ADBD",
        "text.tertiary": "#959FB2",
        "text.disabled": "#4E5666",
        "text.inverse": "#0B0D12",
        "scrim": "#030508B8",
        "highlight": "#FFFFFF0A",
        "focusRingOffset": "#0B0D12",
        "status.success.fg": "#3DD69C",
        "status.success.solid": "#1FAF76",
        "status.success.onSolid": "#03231A",
        "status.warning.fg": "#F7C25A",
        "status.warning.solid": "#E9A23B",
        "status.warning.onSolid": "#2B1A02",
        "status.warning.bg": "#342D26",
        "status.danger.fg": "#FF8585",
        "status.danger.solid": "#CF3B41",
        "status.danger.onSolid": "#FFFFFF",
        "status.info.fg": "#6BC0FA",
        "status.info.solid": "#2F9BE8",
        "status.info.onSolid": "#03192A",
        "transport.lan": "#3DD69C",
        "transport.meshVpn": "#6BC0FA",
        "transport.p2p": "#B49CFF",
        "transport.relay": "#F7C25A",
        "transport.offline": "#959FB2",
        "contentType.text": "#A8B0BF",
        "contentType.code": "#5CD3E8",
        "contentType.url": "#6BC0FA",
        "contentType.html": "#A9ACFF",
        "contentType.rtf": "#A9ACFF",
        "contentType.image": "#F28DCB",
        "contentType.file": "#F2B33D",
        "contentType.color": "#F79AB0",
        "e2ee.online.fg": "#3DD69C",
        "e2ee.online.bg": "#172F2F",
        "e2ee.online.border": "#1A5644",
        "e2ee.localOnly.fg": "#A8B0BF",
        "e2ee.localOnly.bg": "#1D222D",
        "e2ee.localOnly.border": "#2A303D",
        "e2ee.syncing.fg": "#6BC0FA",
        "e2ee.syncing.bg": "#1A2C3F",
        "e2ee.syncing.border": "#204E72",
        "e2ee.attention.fg": "#F7C25A",
        "e2ee.attention.bg": "#342D26",
        "e2ee.attention.border": "#6A502D",
        "code.bg": "#0D1016",
        "code.fg": "#D7DCE6",
        "code.comment": "#7E889A",
        "code.keyword": "#C2A8FF",
        "code.string": "#7FE0B4",
        "code.number": "#F8CC6B",
        "code.function": "#82D2FC",
        "code.punctuation": "#A8B0BF",
        "shadow.color": "#000000",
        "receipt.local.bg": "#00000000",
        "receipt.local.ring": "#9EA7B733",
        "receipt.local.ink": "#9EA7B78F",
        "receipt.online.bg": "#00000000",
        "receipt.online.ring": "#9EA7B75C",
        "receipt.online.ink": "#C4CCDAC7",
        "receipt.limit.bg": "#E59A2414",
        "receipt.limit.ring": "#E59A2466",
        "receipt.limit.ink": "#F0B34CD6",
        "receipt.all.bg": "#3B82F62E",
        "receipt.all.bgHover": "#3B82F647",
        "receipt.all.ring": "#60A5FA5C",
        "receipt.all.ink": "#93C5FDF0",
    ]

    /// Alabaster Paper light palette (`color.light`).
    static let light: [String: String] = [
        "surface.sunken": "#ECEFF4",
        "surface.canvas": "#F5F7FA",
        "surface.base": "#FAFBFD",
        "surface.recess": "#F3F5F9",
        "surface.raised": "#FFFFFF",
        "surface.overlay": "#EEF1F6",
        "surface.floating": "#FFFFFF",
        "border.subtle": "#E6E9F0",
        "border.default": "#D6DCE6",
        "border.strong": "#BCC5D3",
        "text.primary": "#11141A",
        "text.secondary": "#525B6A",
        "text.tertiary": "#576170",
        "text.disabled": "#A5ADB9",
        "text.inverse": "#FFFFFF",
        "scrim": "#1A1C2166",
        "highlight": "#FFFFFFCC",
        "focusRingOffset": "#FFFFFF",
        "status.success.fg": "#0D7A4F",
        "status.success.solid": "#0E8656",
        "status.success.onSolid": "#FFFFFF",
        "status.warning.fg": "#9A5300",
        "status.warning.solid": "#A65E00",
        "status.warning.onSolid": "#FFFFFF",
        "status.warning.bg": "#F7F1E8",
        "status.danger.fg": "#C42B31",
        "status.danger.solid": "#D13A3F",
        "status.danger.onSolid": "#FFFFFF",
        "status.info.fg": "#0A66A8",
        "status.info.solid": "#0B72BC",
        "status.info.onSolid": "#FFFFFF",
        "transport.lan": "#0D7A4F",
        "transport.meshVpn": "#0A66A8",
        "transport.p2p": "#6A3FD0",
        "transport.relay": "#9A5300",
        "transport.offline": "#576170",
        "contentType.text": "#4B505B",
        "contentType.code": "#0A6F80",
        "contentType.url": "#0A66A8",
        "contentType.html": "#4743C9",
        "contentType.rtf": "#4743C9",
        "contentType.image": "#B12F82",
        "contentType.file": "#9A5300",
        "contentType.color": "#B4335A",
        "e2ee.online.fg": "#0D7A4F",
        "e2ee.online.bg": "#E9F4F0",
        "e2ee.online.border": "#ABD5C4",
        "e2ee.localOnly.fg": "#4B505B",
        "e2ee.localOnly.bg": "#F2F0EA",
        "e2ee.localOnly.border": "#DEDAD0",
        "e2ee.syncing.fg": "#0A66A8",
        "e2ee.syncing.bg": "#E9F2F9",
        "e2ee.syncing.border": "#AACEE8",
        "e2ee.attention.fg": "#9A5300",
        "e2ee.attention.bg": "#F7F1E8",
        "e2ee.attention.border": "#E0C7A6",
        "code.bg": "#F7F6F2",
        "code.fg": "#23262D",
        "code.comment": "#626773",
        "code.keyword": "#6A2FD8",
        "code.string": "#0A704F",
        "code.number": "#9A4B04",
        "code.function": "#0863A0",
        "code.punctuation": "#4B505B",
        "shadow.color": "#1A1408",
        "receipt.local.bg": "#00000000",
        "receipt.local.ring": "#0F172A26",
        "receipt.local.ink": "#47556994",
        "receipt.online.bg": "#00000000",
        "receipt.online.ring": "#0F172A47",
        "receipt.online.ink": "#334155C7",
        "receipt.limit.bg": "#B453090F",
        "receipt.limit.ring": "#B4530957",
        "receipt.limit.ink": "#B45309CC",
        "receipt.all.bg": "#2563EB1F",
        "receipt.all.bgHover": "#2563EB33",
        "receipt.all.ring": "#2563EB4D",
        "receipt.all.ink": "#1D4ED8E0",
    ]

    static let accents: [String: [String: [String: String]]] = [
        // Default v2.0 Cobalt palette on the preserved `indigo` storage key.
        "indigo": [
            "dark": [
                "solid": "#245EE2",
                "solidHover": "#1D4ED8",
                "solidPressed": "#1E40AF",
                "onSolid": "#FFFFFF",
                "fg": "#8BB8FF",
                "subtle": "#172238",
                "subtleHover": "#1C2A45",
                "subtleOnCanvas": "#11192B",
                "border": "#26467F",
                "ring": "#3B82F68C",
                "glow": "#3B82F630",
            ],
            "light": [
                "solid": "#1B56D6",
                "solidHover": "#1546B3",
                "solidPressed": "#113A94",
                "onSolid": "#FFFFFF",
                "fg": "#1B56D6",
                "subtle": "#EBF2FF",
                "subtleHover": "#DFEAFF",
                "subtleOnCanvas": "#E5EEFC",
                "border": "#A8C5F8",
                "ring": "#1B56D673",
                "glow": "#1B56D600",
            ],
        ],
        "teal": [
            "dark": [
                "solid": "#2CC5B4",
                "solidHover": "#4AD6C6",
                "solidPressed": "#20AE9F",
                "onSolid": "#04211D",
                "fg": "#5EE3D2",
                "subtle": "#193237",
                "subtleHover": "#1A3C40",
                "subtleOnCanvas": "#102729",
                "border": "#1F6260",
                "ring": "#2CC5B48C",
                "glow": "#2CC5B438",
            ],
            "light": [
                "solid": "#0E7C72",
                "solidHover": "#0B6A62",
                "solidPressed": "#095A53",
                "onSolid": "#FFFFFF",
                "fg": "#0C7067",
                "subtle": "#E9F3F2",
                "subtleHover": "#DDEDEB",
                "subtleOnCanvas": "#E1E9E4",
                "border": "#A3CDC9",
                "ring": "#0E7C7273",
                "glow": "#0E7C7200",
            ],
        ],
        "sky": [
            "dark": [
                "solid": "#3BB4F5",
                "solidHover": "#5CC4F8",
                "solidPressed": "#249EE0",
                "onSolid": "#03192A",
                "fg": "#82D2FC",
                "subtle": "#1B3040",
                "subtleHover": "#1D394D",
                "subtleOnCanvas": "#122432",
                "border": "#265B7B",
                "ring": "#3BB4F58C",
                "glow": "#3BB4F538",
            ],
            "light": [
                "solid": "#0A6DAA",
                "solidHover": "#085D92",
                "solidPressed": "#074F7C",
                "onSolid": "#FFFFFF",
                "fg": "#0863A0",
                "subtle": "#E9F2F7",
                "subtleHover": "#DDEBF3",
                "subtleOnCanvas": "#E1E8E9",
                "border": "#A2C8DF",
                "ring": "#0A6DAA73",
                "glow": "#0A6DAA00",
            ],
        ],
        "violet": [
            "dark": [
                "solid": "#7F55EE",
                "solidHover": "#7447E6",
                "solidPressed": "#683CD6",
                "onSolid": "#FFFFFF",
                "fg": "#C2A8FF",
                "subtle": "#25223F",
                "subtleHover": "#2B264C",
                "subtleOnCanvas": "#1B1731",
                "border": "#423378",
                "ring": "#7F55EE8C",
                "glow": "#7F55EE38",
            ],
            "light": [
                "solid": "#7438E6",
                "solidHover": "#6529D0",
                "solidPressed": "#5822B8",
                "onSolid": "#FFFFFF",
                "fg": "#6A2FD8",
                "subtle": "#F2EDFD",
                "subtleHover": "#ECE3FC",
                "subtleOnCanvas": "#EAE3EE",
                "border": "#CAB3F6",
                "ring": "#7438E673",
                "glow": "#7438E600",
            ],
        ],
        "emerald": [
            "dark": [
                "solid": "#22C384",
                "solidHover": "#3FD298",
                "solidPressed": "#18AB72",
                "onSolid": "#03231A",
                "fg": "#63E3AE",
                "subtle": "#183231",
                "subtleHover": "#183C36",
                "subtleOnCanvas": "#0E2622",
                "border": "#1B614C",
                "ring": "#22C3848C",
                "glow": "#22C38438",
            ],
            "light": [
                "solid": "#0B7A55",
                "solidHover": "#08684A",
                "solidPressed": "#06583E",
                "onSolid": "#FFFFFF",
                "fg": "#0A704F",
                "subtle": "#E9F3F0",
                "subtleHover": "#DDECE7",
                "subtleOnCanvas": "#E1E9E1",
                "border": "#A2CCBE",
                "ring": "#0B7A5573",
                "glow": "#0B7A5500",
            ],
        ],
        "amber": [
            "dark": [
                "solid": "#F2B33D",
                "solidHover": "#F6C35E",
                "solidPressed": "#DE9F2A",
                "onSolid": "#2B1A02",
                "fg": "#F8CC6B",
                "subtle": "#352F27",
                "subtleHover": "#423928",
                "subtleOnCanvas": "#2B2418",
                "border": "#725A2E",
                "ring": "#F2B33D8C",
                "glow": "#F2B33D38",
            ],
            "light": [
                "solid": "#B45A06",
                "solidHover": "#9C4D05",
                "solidPressed": "#854104",
                "onSolid": "#FFFFFF",
                "fg": "#9A4B04",
                "subtle": "#F8F0E9",
                "subtleHover": "#F5E8DC",
                "subtleOnCanvas": "#F0E6DA",
                "border": "#E3C0A0",
                "ring": "#B45A0673",
                "glow": "#B45A0600",
            ],
        ],
    ]

    static func hex(_ key: String, _ scheme: ColorScheme) -> String? {
        (scheme == .dark ? dark : light)[key]
    }

    static func color(_ key: String, _ scheme: ColorScheme) -> Color {
        Color(hex: hex(key, scheme) ?? "#FFFFFF")
    }
}

/// Translucent whisper-glass visual tokens for a single `12×12pt` circular delivery receipt state.
public struct USReceiptTokenSet: Equatable, Sendable {
    public let bgHex: String
    public let bgHoverHex: String?
    public let ringHex: String
    public let inkHex: String

    public init(bgHex: String, bgHoverHex: String? = nil, ringHex: String, inkHex: String) {
        self.bgHex = bgHex
        self.bgHoverHex = bgHoverHex
        self.ringHex = ringHex
        self.inkHex = inkHex
    }

    public var bg: Color { Color(hex: bgHex) }
    public var bgHover: Color { Color(hex: bgHoverHex ?? bgHex) }
    public var ring: Color { Color(hex: ringHex) }
    public var ink: Color { Color(hex: inkHex) }
}

/// Dedicated `USReceiptTokens` namespace exposing `local`, `online`, `limit`, and `all`
/// translucent whisper-glass receipt tints, rings, and inks synced 1:1 with `design/tokens.json`.
public enum USReceiptTokens {
    public static let circleSize: CGFloat = 12
    public static let hitTargetSize: CGFloat = 44

    public static func local(for scheme: ColorScheme) -> USReceiptTokenSet {
        USReceiptTokenSet(
            bgHex: UniSyncTokens.hex("receipt.local.bg", scheme) ?? "#00000000",
            ringHex: UniSyncTokens.hex("receipt.local.ring", scheme) ?? "#9EA7B733",
            inkHex: UniSyncTokens.hex("receipt.local.ink", scheme) ?? "#9EA7B78F"
        )
    }

    public static func online(for scheme: ColorScheme) -> USReceiptTokenSet {
        USReceiptTokenSet(
            bgHex: UniSyncTokens.hex("receipt.online.bg", scheme) ?? "#00000000",
            ringHex: UniSyncTokens.hex("receipt.online.ring", scheme) ?? "#9EA7B75C",
            inkHex: UniSyncTokens.hex("receipt.online.ink", scheme) ?? "#C4CCDAC7"
        )
    }

    public static func limit(for scheme: ColorScheme) -> USReceiptTokenSet {
        USReceiptTokenSet(
            bgHex: UniSyncTokens.hex("receipt.limit.bg", scheme) ?? "#E59A2414",
            ringHex: UniSyncTokens.hex("receipt.limit.ring", scheme) ?? "#E59A2466",
            inkHex: UniSyncTokens.hex("receipt.limit.ink", scheme) ?? "#F0B34CD6"
        )
    }

    public static func all(for scheme: ColorScheme) -> USReceiptTokenSet {
        USReceiptTokenSet(
            bgHex: UniSyncTokens.hex("receipt.all.bg", scheme) ?? "#3B82F62E",
            bgHoverHex: UniSyncTokens.hex("receipt.all.bgHover", scheme) ?? "#3B82F647",
            ringHex: UniSyncTokens.hex("receipt.all.ring", scheme) ?? "#60A5FA5C",
            inkHex: UniSyncTokens.hex("receipt.all.ink", scheme) ?? "#93C5FDF0"
        )
    }

    public static func tokens(for kind: DeliveryReceiptKind, scheme: ColorScheme) -> USReceiptTokenSet {
        switch kind {
        case .local: local(for: scheme)
        case .online: online(for: scheme)
        case .limit: limit(for: scheme)
        case .all: all(for: scheme)
        }
    }

    public static func tokens(for state: DeliveryReceiptState, scheme: ColorScheme) -> USReceiptTokenSet {
        tokens(for: state.kind, scheme: scheme)
    }
}

/// Canonical v2.0 motion tokens from `design/tokens.json` (`motion`) with Reduced Motion fallbacks.
public enum USMotion {
    public static let fastDuration: Double = 0.12
    public static let normalDuration: Double = 0.18
    public static let accordionDuration: Double = 0.22
    public static let slowDuration: Double = 0.24
    public static let receiptPopDuration: Double = 0.28

    /// Apple HIG & `tokens.json` iOS spring (`response: 0.32, dampingFraction: 0.86`).
    public static func spring(reduceMotion: Bool) -> Animation? {
        reduceMotion ? .easeOut(duration: fastDuration) : .spring(response: 0.32, dampingFraction: 0.86)
    }

    /// Zero-eye-travel inline accordion expand/collapse curve (`220ms cubic-bezier(0.22, 1, 0.36, 1)`).
    public static func accordion(reduceMotion: Bool) -> Animation? {
        reduceMotion
            ? .easeOut(duration: fastDuration)
            : .timingCurve(0.22, 1.0, 0.36, 1.0, duration: accordionDuration)
    }

    /// Subtle promotion spring pop when a receipt upgrades to 100% Circle acked (`280ms`).
    public static func receiptPop(reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .spring(response: receiptPopDuration, dampingFraction: 0.68)
    }
}

enum ThemeMode: String, CaseIterable, Identifiable, Sendable {
    case system, dark, light
    var id: String { rawValue }
}

enum AccentPalette: String, CaseIterable, Identifiable, Sendable {
    case indigo, teal, sky, violet, emerald, amber
    var id: String { rawValue }

    /// Human-readable label synced with `design/tokens.json` (`accent.labels`: `"indigo": "Cobalt"`).
    var displayName: String {
        switch self {
        case .indigo: "Cobalt"
        case .teal: "Teal"
        case .sky: "Sky"
        case .violet: "Violet"
        case .emerald: "Emerald"
        case .amber: "Amber"
        }
    }

    func hex(_ key: String, for scheme: ColorScheme) -> String? {
        UniSyncTokens.accents[rawValue]?[scheme == .dark ? "dark" : "light"]?[key]
    }

    func color(_ key: String, for scheme: ColorScheme) -> Color {
        Color(hex: hex(key, for: scheme) ?? "#FFFFFF")
    }

    func solid(for scheme: ColorScheme) -> Color { color("solid", for: scheme) }
    func onSolid(for scheme: ColorScheme) -> Color { color("onSolid", for: scheme) }
    func fg(for scheme: ColorScheme) -> Color { color("fg", for: scheme) }

    /// Contrast-safe fill color for Apple system controls that always render white labels over
    /// `.tint` (such as SwiftUI's `PasteButton`), preserving >= 4.5:1 contrast across all 6 accents.
    func whiteTextFill(for scheme: ColorScheme) -> Color {
        if scheme == .dark {
            let onSolidHex = UniSyncTokens.accents[rawValue]?["dark"]?["onSolid"]?.uppercased()
            if onSolidHex == "#FFFFFF" {
                return solid(for: .dark)
            }
            return solid(for: .light)
        }
        return solid(for: .light)
    }
}

/// WCAG AA contrast-verified primary button style using `accent.solid` and `accent.onSolid`
/// across all 6 accents in both Light and Dark mode (preventing white-on-amber / white-on-teal failures).
struct UniSyncProminentButtonStyle: ButtonStyle {
    let accent: AccentPalette
    let schemeOverride: ColorScheme?
    var fullWidth: Bool = false

    @Environment(\.colorScheme) private var systemScheme
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(accent: AccentPalette, schemeOverride: ColorScheme? = nil, fullWidth: Bool = false) {
        self.accent = accent
        self.schemeOverride = schemeOverride
        self.fullWidth = fullWidth
    }

    func makeBody(configuration: Configuration) -> some View {
        let effectiveScheme = schemeOverride ?? systemScheme
        let fill = configuration.isPressed
            ? accent.color("solidPressed", for: effectiveScheme)
            : accent.color("solid", for: effectiveScheme)
        let fg = accent.color("onSolid", for: effectiveScheme)

        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(isEnabled ? fg : UniSyncTokens.color("text.disabled", effectiveScheme))
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(maxWidth: fullWidth ? .infinity : nil, minHeight: 44)
            .background(
                isEnabled ? fill : UniSyncTokens.color("surface.overlay", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .opacity(configuration.isPressed ? 0.94 : 1.0)
            .scaleEffect(!reduceMotion && configuration.isPressed ? 0.985 : 1.0)
            .animation(reduceMotion ? nil : .easeOut(duration: USMotion.fastDuration), value: configuration.isPressed)
    }
}

/// Secondary button style anchored to UniSync `surface.overlay` + `border.default`.
struct UniSyncSecondaryButtonStyle: ButtonStyle {
    let schemeOverride: ColorScheme?
    var fullWidth: Bool = false

    @Environment(\.colorScheme) private var systemScheme
    @Environment(\.isEnabled) private var isEnabled

    init(schemeOverride: ColorScheme? = nil, fullWidth: Bool = false) {
        self.schemeOverride = schemeOverride
        self.fullWidth = fullWidth
    }

    func makeBody(configuration: Configuration) -> some View {
        let effectiveScheme = schemeOverride ?? systemScheme
        configuration.label
            .font(.subheadline.weight(.medium))
            .foregroundStyle(
                isEnabled
                    ? UniSyncTokens.color("text.primary", effectiveScheme)
                    : UniSyncTokens.color("text.disabled", effectiveScheme)
            )
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(maxWidth: fullWidth ? .infinity : nil, minHeight: 44)
            .background(
                UniSyncTokens.color("surface.overlay", effectiveScheme).opacity(configuration.isPressed ? 0.78 : 1.0),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
            )
    }
}

@MainActor final class UniSyncAppearance: ObservableObject {
    private let defaults: UserDefaults
    @Published var mode: ThemeMode { didSet { defaults.set(mode.rawValue, forKey: "appearance.mode") } }
    @Published var accent: AccentPalette { didSet { defaults.set(accent.rawValue, forKey: "appearance.accent") } }
    init(defaults: UserDefaults = UniSyncSharedContainer.sharedDefaults()) {
        UniSyncSharedContainer.migrateLegacyAppearanceDefaultsIfNeeded(shared: defaults)
        self.defaults = defaults
        mode = ThemeMode(rawValue: defaults.string(forKey: "appearance.mode") ?? "") ?? .system
        accent = AccentPalette(rawValue: defaults.string(forKey: "appearance.accent") ?? "") ?? .indigo
    }
    var colorScheme: ColorScheme? {
        switch mode { case .system: return nil; case .dark: return .dark; case .light: return .light }
    }
    func effectiveScheme(for systemScheme: ColorScheme) -> ColorScheme {
        colorScheme ?? systemScheme
    }
}
