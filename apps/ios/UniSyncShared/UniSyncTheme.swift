import SwiftUI

extension Color {
    init(hex: String) {
        let value = UInt64(hex.dropFirst(), radix: 16) ?? 0
        let hasAlpha = hex.count == 9
        let rgb = hasAlpha ? value >> 8 : value
        self.init(.sRGB, red: Double((rgb >> 16) & 255) / 255, green: Double((rgb >> 8) & 255) / 255, blue: Double(rgb & 255) / 255, opacity: hasAlpha ? Double(value & 255) / 255 : 1)
    }
}

enum UniSyncTokens {
    static let dark: [String: String] = [
        "surface.sunken": "#08090D",
        "surface.canvas": "#0B0D12",
        "surface.base": "#10131A",
        "surface.raised": "#161A23",
        "surface.overlay": "#1D222D",
        "surface.floating": "#252B38",
        "border.subtle": "#1E232D",
        "border.default": "#2A303D",
        "border.strong": "#3A4252",
        "text.primary": "#ECEFF5",
        "text.secondary": "#A8B0BF",
        "text.tertiary": "#8C95A6",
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
        "transport.offline": "#8C95A6",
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
    ]
    static let light: [String: String] = [
        "surface.sunken": "#EEEBE4",
        "surface.canvas": "#F6F4EF",
        "surface.base": "#FAF9F6",
        "surface.raised": "#FFFFFF",
        "surface.overlay": "#F2F0EA",
        "surface.floating": "#FFFFFF",
        "border.subtle": "#ECE8E0",
        "border.default": "#DEDAD0",
        "border.strong": "#C8C2B6",
        "text.primary": "#17191E",
        "text.secondary": "#4B505B",
        "text.tertiary": "#5D626E",
        "text.disabled": "#A9ACB3",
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
        "transport.offline": "#5D626E",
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
    ]
    static let accents: [String: [String: [String: String]]] = [
        "indigo": [
            "dark": [
                "solid": "#5F63F2",
                "solidHover": "#5458E8",
                "solidPressed": "#4A4ED8",
                "onSolid": "#FFFFFF",
                "fg": "#A3A6FF",
                "subtle": "#202440",
                "subtleHover": "#25294C",
                "subtleOnCanvas": "#171931",
                "border": "#35397A",
                "ring": "#5F63F28C",
                "glow": "#5F63F238",
            ],
            "light": [
                "solid": "#4B48E0",
                "solidHover": "#3F3CCB",
                "solidPressed": "#3633B5",
                "onSolid": "#FFFFFF",
                "fg": "#4340D2",
                "subtle": "#EFEFFC",
                "subtleHover": "#E6E5FB",
                "subtleOnCanvas": "#E7E5EE",
                "border": "#BBB9F3",
                "ring": "#4B48E073",
                "glow": "#4B48E000",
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
    static func color(_ key: String, _ scheme: ColorScheme) -> Color {
        Color(hex: (scheme == .dark ? dark : light)[key] ?? "#FFFFFF")
    }
}

enum ThemeMode: String, CaseIterable, Identifiable, Sendable {
    case system, dark, light
    var id: String { rawValue }
}

enum AccentPalette: String, CaseIterable, Identifiable, Sendable {
    case indigo, teal, sky, violet, emerald, amber
    var id: String { rawValue }
    func color(_ key: String, for scheme: ColorScheme) -> Color {
        Color(hex: UniSyncTokens.accents[rawValue]?[scheme == .dark ? "dark" : "light"]?[key] ?? "#FFFFFF")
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
            .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: configuration.isPressed)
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
