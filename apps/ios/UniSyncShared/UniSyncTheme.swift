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

extension UniSyncTokens {
    static func hex(_ key: String, _ scheme: ColorScheme) -> String? {
        (scheme == .dark ? dark : light)[key]
    }

    static func color(_ key: String, _ scheme: ColorScheme) -> Color {
        Color(hex: hex(key, scheme) ?? "#FFFFFF")
    }
}

/// The theme's secondary text. The system's `.secondary` gray is about 3.4:1 on white, under the 4.5:1 floor.
struct SecondaryTextStyle: ShapeStyle {
    func resolve(in environment: EnvironmentValues) -> Color {
        UniSyncTokens.color("text.secondary", environment.colorScheme)
    }
}

extension ShapeStyle where Self == SecondaryTextStyle {
    static var secondaryText: SecondaryTextStyle { SecondaryTextStyle() }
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
    var displayName: String {
        switch self { case .system: return "System"; case .dark: return "Dark"; case .light: return "Light" }
    }
}

enum AccentPalette: String, CaseIterable, Identifiable, Sendable {
    case indigo, teal, sky, violet, emerald, amber
    var id: String { rawValue }

    var displayName: String { UniSyncTokens.accentLabels[rawValue] ?? rawValue }

    func hex(_ key: String, for scheme: ColorScheme) -> String? {
        UniSyncTokens.accents[rawValue]?[scheme == .dark ? "dark" : "light"]?[key]
    }

    func color(_ key: String, for scheme: ColorScheme) -> Color {
        Color(hex: hex(key, for: scheme) ?? "#FFFFFF")
    }

    func solid(for scheme: ColorScheme) -> Color {
        // The regular light emerald fill falls just below 4.5:1 against white text.
        color(self == .emerald && scheme == .light ? "solidHover" : "solid", for: scheme)
    }
    func onSolid(for scheme: ColorScheme) -> Color { color("onSolid", for: scheme) }

    func fg(for scheme: ColorScheme) -> Color { color("fg", for: scheme) }

    /// Contrast-safe fill color for Apple system controls that always render white labels over
    /// `.tint` (such as SwiftUI's `PasteButton`), preserving >= 4.5:1 contrast across all 6 accents.
    func whiteTextFill(for scheme: ColorScheme) -> Color {
        solid(for: .light)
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
            : accent.solid(for: effectiveScheme)
        let fg = configuration.isPressed && effectiveScheme == .dark && accent == .indigo
            ? Color.white : accent.onSolid(for: effectiveScheme)

        configuration.label
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(isEnabled ? fg : UniSyncTokens.color("text.disabled", effectiveScheme))
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(maxWidth: fullWidth ? .infinity : nil, minHeight: 44)
            .background(
                isEnabled ? fill : UniSyncTokens.color("surface.overlay", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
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
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .stroke(UniSyncTokens.color("border.control", effectiveScheme), lineWidth: 1)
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
