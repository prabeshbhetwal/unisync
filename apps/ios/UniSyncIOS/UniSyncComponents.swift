import SwiftUI

struct UniSyncLogoMark: View {
    var body: some View {
        GeometryReader { geometry in
            let s = min(geometry.size.width, geometry.size.height)
            ZStack {
                RoundedRectangle(cornerRadius: s * 0.24, style: .continuous)
                    .fill(
                        LinearGradient(
                            colors: [Color(hex: "#14B8A6"), Color(hex: "#1C8FB8"), Color(hex: "#4F46E5")],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        )
                    )
                Canvas { context, size in
                    let scale = min(size.width, size.height) / 512.0
                    context.scaleBy(x: scale, y: scale)
                    let emblemColor = Color(hex: "#FFFFFF")
                    let cardSize = CGSize(width: 176, height: 208)
                    let clipSize = CGSize(width: 88, height: 52)
                    let keyholeSize = CGSize(width: 32, height: 32)
                    let cardA = Path(roundedRect: CGRect(origin: CGPoint(x: 128, y: 122), size: cardSize), cornerRadius: 44)
                    let cardB = Path(roundedRect: CGRect(origin: CGPoint(x: 208, y: 186), size: cardSize), cornerRadius: 44)
                    context.stroke(cardA, with: .color(emblemColor), lineWidth: 40)
                    context.stroke(cardB, with: .color(emblemColor), lineWidth: 40)
                    context.fill(
                        Path(roundedRect: CGRect(origin: CGPoint(x: 172, y: 94), size: clipSize), cornerRadius: 26),
                        with: .color(emblemColor)
                    )
                    context.fill(
                        Path(ellipseIn: CGRect(origin: CGPoint(x: 240, y: 232), size: keyholeSize)),
                        with: .color(emblemColor)
                    )
                    var stem = Path()
                    stem.move(to: CGPoint(x: 250, y: 254))
                    stem.addLine(to: CGPoint(x: 246, y: 284))
                    stem.addLine(to: CGPoint(x: 266, y: 284))
                    stem.addLine(to: CGPoint(x: 262, y: 254))
                    stem.closeSubpath()
                    context.fill(stem, with: .color(emblemColor))
                }
            }
            .frame(width: s, height: s)
        }
        .aspectRatio(1, contentMode: .fit)
        .accessibilityLabel("UniSync")
    }
}

struct E2EEStatusChip: View {
    let status: CircleStatus
    var accessibilityID: String? = "app.encryptionHelp"
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var showingHelp = false

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        Button { showingHelp = true } label: {
            HStack(spacing: 5) {
                Image(systemName: status.glyph)
                    .font(.caption.weight(.semibold))
                    .symbolEffect(.pulse, isActive: status.syncing && !reduceMotion)
                    .accessibilityHidden(true)
                Text(status.label)
                    .font(.caption.weight(.medium).monospacedDigit())
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
            }
            .fixedSize(horizontal: true, vertical: false)
            .padding(.horizontal, 10)
            .frame(minHeight: 32)
            .foregroundStyle(UniSyncTokens.color("e2ee.\(status.style).fg", effectiveScheme))
            .background(UniSyncTokens.color("e2ee.\(status.style).bg", effectiveScheme), in: Capsule())
            .overlay(Capsule().stroke(UniSyncTokens.color("e2ee.\(status.style).border", effectiveScheme), lineWidth: 1))
            .frame(minWidth: 44, minHeight: 44)
        }
        .buttonStyle(.plain)
        .fixedSize(horizontal: true, vertical: false)
        .accessibilityIdentifier(accessibilityID ?? "")
        .accessibilityLabel(accessibilityDescription)
        .popover(isPresented: $showingHelp) {
            ViewThatFits(in: .vertical) {
                explanation.fixedSize(horizontal: false, vertical: true)
                ScrollView { explanation }
            }
            .presentationCompactAdaptation(.popover)
        }
    }

    private var accessibilityDescription: String {
        let detail = status.peers.isEmpty
            ? "No paired devices."
            : "\(status.onlineCount) of \(status.peers.count) devices online."
        return "End-to-end encrypted. \(status.label). \(detail) Tap for details."
    }

    private var explanation: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("End-to-end encryption", systemImage: "lock.shield")
                .font(.headline)
            Text("UniSync encrypts clipboard items and files on the sending device. Only paired devices in your Circle can decrypt them, even when the connection uses a relay.")
                .font(.subheadline)
            Text(status.peers.isEmpty ? "This device has no paired devices." : "\(status.onlineCount) of \(status.peers.count) paired devices online.")
                .font(.footnote.monospacedDigit())
                .foregroundStyle(.secondary)
            Button("Done") { showingHelp = false }
                .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
        }
        .padding()
        .frame(idealWidth: 300, maxWidth: 360, alignment: .leading)
    }
}

@MainActor
@ToolbarContentBuilder
func e2eeToolbarItem(
    placement: ToolbarItemPlacement,
    status: CircleStatus,
    accessibilityID: String? = "app.encryptionHelp"
) -> some ToolbarContent {
#if compiler(>=6.2)
    if #available(iOS 26.0, *) {
        ToolbarItem(placement: placement) {
            E2EEStatusChip(status: status, accessibilityID: accessibilityID)
        }
        .sharedBackgroundVisibility(.hidden)
    } else {
        ToolbarItem(placement: placement) {
            E2EEStatusChip(status: status, accessibilityID: accessibilityID)
        }
    }
#else
    ToolbarItem(placement: placement) {
        E2EEStatusChip(status: status, accessibilityID: accessibilityID)
    }
#endif
}

struct TransportTierBadge: View {
    let tier: TransportTier
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        HStack(spacing: 4) {
            Circle()
                .fill(UniSyncTokens.color("transport.\(tier.statusColorToken)", effectiveScheme))
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)
            Text(tier.statusTitle)
                .font(.caption2.weight(.semibold))
        }
        .foregroundStyle(UniSyncTokens.color("transport.\(tier.statusColorToken)", effectiveScheme))
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
    }
}

struct ContentTypeBadge: View {
    let type: PasteContentType
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        Label(type.title, systemImage: type.symbol)
            .font(.caption.weight(.medium))
            .foregroundStyle(UniSyncTokens.color("contentType.\(type.token)", effectiveScheme))
    }
}

struct UniSyncPill: View {
    enum Variant {
        case neutral
        case accent
        case status(String)
    }

    let text: String
    var symbol: String? = nil
    var variant: Variant = .neutral
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        HStack(spacing: 4) {
            if let symbol {
                Image(systemName: symbol)
                    .font(.caption2.weight(.semibold))
                    .accessibilityHidden(true)
            }
            Text(text)
                .font(.caption2.weight(.semibold))
                .lineLimit(1)
        }
        .foregroundStyle(foregroundColor)
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(backgroundColor, in: Capsule())
        .overlay(Capsule().stroke(borderColor, lineWidth: 1))
    }

    private var foregroundColor: Color {
        switch variant {
        case .neutral: UniSyncTokens.color("text.secondary", effectiveScheme)
        case .accent: appearance.accent.color("fg", for: effectiveScheme)
        case .status(let token): UniSyncTokens.color("e2ee.\(token).fg", effectiveScheme)
        }
    }

    private var backgroundColor: Color {
        switch variant {
        case .neutral: UniSyncTokens.color("surface.overlay", effectiveScheme)
        case .accent: appearance.accent.color("subtle", for: effectiveScheme)
        case .status(let token): UniSyncTokens.color("e2ee.\(token).bg", effectiveScheme)
        }
    }

    private var borderColor: Color {
        switch variant {
        case .neutral: UniSyncTokens.color("border.subtle", effectiveScheme)
        case .accent: appearance.accent.color("border", for: effectiveScheme)
        case .status(let token): UniSyncTokens.color("e2ee.\(token).border", effectiveScheme)
        }
    }
}

struct SectionCard<Content: View>: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @ViewBuilder var content: Content

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        content
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                UniSyncTokens.color("surface.raised", effectiveScheme),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
            )
    }
}

struct ToastBanner: View {
    let text: String
    var symbol: String = "checkmark.circle.fill"
    var kind: StatusToastKind = .info
    let actionTitle: String?
    let action: (() -> Void)?
    let onDismiss: () -> Void

    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dragOffsetY: CGFloat = 0

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var glyphColor: Color {
        switch kind {
        case .info: UniSyncTokens.color("status.info.fg", effectiveScheme)
        case .success: UniSyncTokens.color("status.success.fg", effectiveScheme)
        case .warning: UniSyncTokens.color("status.warning.fg", effectiveScheme)
        }
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(glyphColor)
                .accessibilityHidden(true)

            Text(text)
                .font(.footnote.weight(.medium))
                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                .lineLimit(2)
                .multilineTextAlignment(.leading)

            Spacer(minLength: 4)

            if let actionTitle, let action {
                Button(actionTitle, action: action)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(appearance.accent.color("fg", for: effectiveScheme))
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }

            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .accessibilityHidden(true)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss notification")
        }
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .padding(.vertical, 4)
        .background {
            if reduceTransparency {
                Capsule().fill(UniSyncTokens.color("surface.floating", effectiveScheme))
            } else {
                Capsule().fill(.regularMaterial)
            }
        }
        .overlay(
            Capsule()
                .stroke(UniSyncTokens.color("border.default", effectiveScheme), lineWidth: 1)
        )
        .shadow(
            color: UniSyncTokens.color("shadow.color", effectiveScheme).opacity(effectiveScheme == .dark ? 0.35 : 0.12),
            radius: 10,
            y: 4
        )
        .padding(.horizontal, 16)
        .offset(y: min(0, dragOffsetY))
        .gesture(
            DragGesture(minimumDistance: 12)
                .onChanged { value in
                    if value.translation.height < 0 {
                        dragOffsetY = value.translation.height
                    }
                }
                .onEnded { value in
                    if value.translation.height < -24 {
                        onDismiss()
                    } else if reduceMotion {
                        dragOffsetY = 0
                    } else {
                        withAnimation(.spring(duration: 0.22)) { dragOffsetY = 0 }
                    }
                }
        )
    }
}

struct AccentPicker: View {
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 44), spacing: 4)], spacing: 4) {
            ForEach(AccentPalette.allCases) { accent in
                let selected = appearance.accent == accent
                Button {
                    appearance.accent = accent
                } label: {
                    VStack(spacing: 4) {
                        Circle()
                            .fill(accent.solid(for: effectiveScheme))
                            .frame(width: 30, height: 30)
                            .overlay {
                                if selected {
                                    Image(systemName: "checkmark")
                                        .font(.caption.bold())
                                        .foregroundStyle(accent.onSolid(for: effectiveScheme))
                                        .accessibilityHidden(true)
                                }
                            }
                            .overlay {
                                if selected {
                                    Circle()
                                        .stroke(accent.color("ring", for: effectiveScheme), lineWidth: 2)
                                        .padding(-3)
                                }
                            }
                        Text(accent.rawValue.capitalized)
                            .font(.caption2)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, minHeight: 52)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(accent.rawValue.capitalized)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .sensoryFeedback(.selection, trigger: appearance.accent)
    }
}
