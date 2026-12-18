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

struct SmartLensBadge: View {
    let lens: SmartLens
    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var tintColor: Color {
        switch lens {
        case .codes: appearance.accent.fg(for: effectiveScheme)
        case .notes: UniSyncTokens.color("contentType.text", effectiveScheme)
        case .webContacts: UniSyncTokens.color("contentType.url", effectiveScheme)
        case .devDesign: UniSyncTokens.color("contentType.code", effectiveScheme)
        case .media: UniSyncTokens.color("contentType.image", effectiveScheme)
        case .files: UniSyncTokens.color("contentType.file", effectiveScheme)
        }
    }

    var body: some View {
        Label(lens.title, systemImage: lens.symbol)
            .font(.caption.weight(.semibold))
            .foregroundStyle(tintColor)
    }
}

struct OtpSmartCard: View {
    let item: PasteItem
    let masked: Bool
    var receiptState: DeliveryReceiptState? = nil
    var receiptEntries: [PeerReceiptEntry] = []
    let onToggleMask: () -> Void
    let onCopy: () -> Void
    let onBurn: () -> Void
    var onAutoFillAndBurn: (() -> Void)? = nil
    let onDismissNotOtp: () -> Void
    var onInspectReceipt: (() -> Void)? = nil
    var onOpenDetails: (() -> Void)? = nil

    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    var body: some View {
        if let otp = item.otpInfo {
            TimelineView(.periodic(from: .now, by: 1)) { context in
                let now = context.date
                let remaining = item.remainingOtpSeconds(at: now)
                let countdown = item.formattedOtpCountdown(at: now) ?? "5:00"
                let isExpiringSoon = (remaining ?? 300) <= 60

                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        HStack(spacing: 6) {
                            Image(systemName: "key.fill")
                                .font(.caption.weight(.bold))
                                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                .accessibilityHidden(true)
                            Text(otp.displayServiceName)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                .lineLimit(1)
                        }
                        UniSyncPill(text: otp.channel.title, symbol: otp.channel.symbol, variant: .accent)
                        Spacer(minLength: 4)
                        HStack(spacing: 4) {
                            Image(systemName: "timer")
                                .font(.caption2.weight(.semibold))
                                .accessibilityHidden(true)
                            Text(countdown)
                                .font(.caption.weight(.semibold).monospacedDigit())
                        }
                        .foregroundStyle(
                            isExpiringSoon
                                ? UniSyncTokens.color("status.warning.fg", effectiveScheme)
                                : UniSyncTokens.color("status.success.fg", effectiveScheme)
                        )
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(
                            isExpiringSoon
                                ? UniSyncTokens.color("e2ee.attention.bg", effectiveScheme)
                                : UniSyncTokens.color("e2ee.online.bg", effectiveScheme),
                            in: Capsule()
                        )
                        .accessibilityIdentifier("otp.countdown")

                        if let receiptState {
                            DeliveryReceiptBadge(
                                state: receiptState,
                                entries: receiptEntries,
                                schemeOverride: effectiveScheme,
                                compactLayout: true,
                                onOpenPopover: onInspectReceipt
                            )
                        }
                    }

                    HStack(alignment: .center, spacing: 10) {
                        Text(masked ? otp.maskedDisplayCode : otp.formattedDisplayCode)
                            .font(.system(.title2, design: .monospaced).weight(.bold))
                            .tracking(2)
                            .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                            .accessibilityIdentifier("otp.codeText")
                            .accessibilityLabel(masked ? "Hidden verification code" : "Verification code \(otp.code)")

                        Spacer()

                        Button(action: onToggleMask) {
                            Image(systemName: masked ? "eye" : "eye.slash")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .accessibilityHidden(true)
                                .frame(minWidth: 44, minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("otp.toggleMask")
                        .accessibilityLabel(masked ? "Reveal verification code" : "Mask verification code")
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(
                        UniSyncTokens.color("code.bg", effectiveScheme),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )

                    HStack(spacing: 8) {
                        Button(action: onAutoFillAndBurn ?? onCopy) {
                            Label(
                                onAutoFillAndBurn != nil ? "Auto-Fill & Burn" : "Copy",
                                systemImage: onAutoFillAndBurn != nil ? "bolt.fill" : "doc.on.doc.fill"
                            )
                            .font(.footnote.weight(.semibold))
                            .frame(maxWidth: .infinity, minHeight: 38)
                        }
                        .buttonStyle(UniSyncProminentButtonStyle(accent: appearance.accent, schemeOverride: effectiveScheme))
                        .accessibilityIdentifier("otp.copy")

                        if onAutoFillAndBurn != nil {
                            Button(action: onCopy) {
                                Image(systemName: "doc.on.doc")
                                    .font(.footnote.weight(.semibold))
                                    .accessibilityHidden(true)
                                    .frame(minWidth: 44, minHeight: 44)
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .background(
                                        UniSyncTokens.color("surface.overlay", effectiveScheme),
                                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                                            .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                                    )
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Copy only")
                        }

                        Button(action: onBurn) {
                            Label("Burn", systemImage: "flame.fill")
                                .font(.footnote.weight(.semibold))
                                .padding(.horizontal, 10)
                                .frame(minHeight: 44)
                                .foregroundStyle(UniSyncTokens.color("status.danger.fg", effectiveScheme))
                                .background(
                                    UniSyncTokens.color("surface.overlay", effectiveScheme),
                                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                                )
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("otp.burn")

                        Button(action: onDismissNotOtp) {
                            Image(systemName: "hand.raised.slash")
                                .font(.caption.weight(.semibold))
                                .accessibilityHidden(true)
                                .frame(minWidth: 44, minHeight: 44)
                                .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                .background(
                                    UniSyncTokens.color("surface.overlay", effectiveScheme),
                                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .stroke(UniSyncTokens.color("border.subtle", effectiveScheme), lineWidth: 1)
                                )
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("otp.notAnOtp")
                        .accessibilityLabel("Not an OTP")
                    }

                    HStack(spacing: 6) {
                        Text(item.sourceDevice)
                        if let sender = otp.senderLabel, !sender.isEmpty, sender != otp.displayServiceName {
                            Text("·")
                            Text(sender)
                        }
                        Spacer()
                        if let onOpenDetails {
                            Button("Details", action: onOpenDetails)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(appearance.accent.fg(for: effectiveScheme))
                                .buttonStyle(.plain)
                        }
                    }
                    .font(.caption)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    UniSyncTokens.color("surface.raised", effectiveScheme),
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .stroke(appearance.accent.color("border", for: effectiveScheme), lineWidth: 1.5)
                )
            }
        }
    }
}

// MARK: - 12pt Translucent Whisper-Glass Circular Delivery Receipt (DESIGN.md §3.2b)

/// Pure `12×12pt` vector visual mark for a clipboard item's delivery receipt state:
/// - `.local`: hollow whisper ring + single checkmark
/// - `.online`: hairline neutral ring + double checkmark
/// - `.sizeLimit`: translucent dashed amber ring + downward arrow
/// - `.allDevices`: translucent tinted Cobalt glass (18% dark / 12% light) + subtle rim + double checkmark
struct DeliveryReceiptMark: View {
    let state: DeliveryReceiptState
    let scheme: ColorScheme
    var invertedOnVibrantFill: Bool = false

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @State private var popScale: CGFloat = 1.0

    private var tokenSet: USReceiptTokenSet {
        USReceiptTokens.tokens(for: state, scheme: scheme)
    }

    private var fillColor: Color {
        if invertedOnVibrantFill {
            return state.kind == .all ? Color.white.opacity(0.24) : Color.white.opacity(0.10)
        }
        if reduceTransparency {
            switch state.kind {
            case .local, .online:
                return UniSyncTokens.color("surface.raised", scheme)
            case .limit:
                return UniSyncTokens.color("e2ee.attention.bg", scheme)
            case .all:
                return AccentPalette.indigo.color("subtle", for: scheme)
            }
        }
        return tokenSet.bg
    }

    private var ringColor: Color {
        if invertedOnVibrantFill {
            return Color.white.opacity(state.kind == .all ? 0.45 : 0.35)
        }
        if reduceTransparency {
            switch state.kind {
            case .local: return UniSyncTokens.color("border.default", scheme)
            case .online: return UniSyncTokens.color("border.strong", scheme)
            case .limit: return UniSyncTokens.color("status.warning.fg", scheme)
            case .all: return AccentPalette.indigo.color("border", for: scheme)
            }
        }
        return tokenSet.ring
    }

    private var inkColor: Color {
        if invertedOnVibrantFill {
            return Color.white.opacity(0.95)
        }
        if reduceTransparency {
            switch state.kind {
            case .local: return UniSyncTokens.color("text.tertiary", scheme)
            case .online: return UniSyncTokens.color("text.secondary", scheme)
            case .limit: return UniSyncTokens.color("status.warning.fg", scheme)
            case .all: return AccentPalette.indigo.fg(for: scheme)
            }
        }
        return tokenSet.ink
    }

    var body: some View {
        ZStack {
            Circle()
                .fill(fillColor)

            if state.kind == .limit {
                Circle()
                    .strokeBorder(
                        ringColor,
                        style: StrokeStyle(lineWidth: 1, dash: [2.2, 1.7])
                    )
            } else {
                Circle()
                    .strokeBorder(ringColor, lineWidth: 1)
            }

            receiptGlyph
                .stroke(
                    inkColor,
                    style: StrokeStyle(lineWidth: 1.35, lineCap: .round, lineJoin: .round)
                )
                .frame(width: 7.5, height: 7.5)
        }
        .frame(width: USReceiptTokens.circleSize, height: USReceiptTokens.circleSize)
        .scaleEffect(popScale)
        .onChange(of: state.kind) { oldKind, newKind in
            guard newKind == .all, oldKind != .all, !reduceMotion else { return }
            popScale = 0.84
            withAnimation(USMotion.receiptPop(reduceMotion: false)) {
                popScale = 1.14
            }
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(160))
                withAnimation(USMotion.spring(reduceMotion: false)) {
                    popScale = 1.0
                }
            }
        }
        .accessibilityHidden(true)
    }

    private var receiptGlyph: Path {
        Path { path in
            switch state.kind {
            case .local:
                // Single crisp checkmark normalized to 7.5×7.5pt box
                path.move(to: CGPoint(x: 1.3, y: 4.1))
                path.addLine(to: CGPoint(x: 3.1, y: 5.9))
                path.addLine(to: CGPoint(x: 6.3, y: 2.1))
            case .online, .all:
                // Double crisp checkmark normalized to 7.5×7.5pt box
                path.move(to: CGPoint(x: 0.7, y: 4.1))
                path.addLine(to: CGPoint(x: 2.1, y: 5.6))
                path.addLine(to: CGPoint(x: 4.9, y: 2.0))
                path.move(to: CGPoint(x: 2.8, y: 4.1))
                path.addLine(to: CGPoint(x: 4.2, y: 5.6))
                path.addLine(to: CGPoint(x: 7.0, y: 2.0))
            case .limit:
                // Downward arrow normalized to 7.5×7.5pt box
                path.move(to: CGPoint(x: 3.75, y: 1.4))
                path.addLine(to: CGPoint(x: 3.75, y: 5.8))
                path.move(to: CGPoint(x: 2.0, y: 4.1))
                path.addLine(to: CGPoint(x: 3.75, y: 5.9))
                path.addLine(to: CGPoint(x: 5.5, y: 4.1))
            }
        }
    }
}

/// Interactive `12×12pt` translucent circular delivery receipt badge with a guaranteed `44×44pt`
/// Apple HIG accessible tap target that opens a crisp per-device receipt breakdown popover.
struct DeliveryReceiptBadge: View {
    let state: DeliveryReceiptState
    var entries: [PeerReceiptEntry] = []
    var schemeOverride: ColorScheme? = nil
    var invertedOnVibrantFill: Bool = false
    var interactive: Bool = true
    /// Trims extra visual padding around the 44pt target when nested inside dense meta rows,
    /// while preserving the full `44×44pt` tap target via `.contentShape(Rectangle())`.
    var compactLayout: Bool = false
    var onOpenPopover: (() -> Void)? = nil

    @Environment(\.colorScheme) private var systemScheme
    @State private var showingPopover = false

    private var effectiveScheme: ColorScheme { schemeOverride ?? systemScheme }

    var body: some View {
        if interactive {
            Button {
                onOpenPopover?()
                showingPopover = true
            } label: {
                DeliveryReceiptMark(
                    state: state,
                    scheme: effectiveScheme,
                    invertedOnVibrantFill: invertedOnVibrantFill
                )
                .frame(minWidth: USReceiptTokens.hitTargetSize, minHeight: USReceiptTokens.hitTargetSize)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(compactLayout ? -10 : 0)
            .accessibilityIdentifier("receipt.badge.\(state.kind.rawValue)")
            .accessibilityLabel(state.accessibilitySummary)
            .accessibilityHint("Double-tap to view per-device delivery status.")
            .popover(isPresented: $showingPopover) {
                DeliveryReceiptPopoverView(
                    state: state,
                    entries: entries,
                    schemeOverride: effectiveScheme,
                    onDone: { showingPopover = false }
                )
                .presentationCompactAdaptation(.popover)
            }
        } else {
            DeliveryReceiptMark(
                state: state,
                scheme: effectiveScheme,
                invertedOnVibrantFill: invertedOnVibrantFill
            )
            .accessibilityElement(children: .ignore)
            .accessibilityIdentifier("receipt.badge.\(state.kind.rawValue)")
            .accessibilityLabel(state.accessibilitySummary)
        }
    }
}

/// Crisp per-device delivery receipt breakdown popover listing every paired Circle peer
/// (`Origin`, `Cached`, `Sleeping · Queued`, `On demand`).
struct DeliveryReceiptPopoverView: View {
    let state: DeliveryReceiptState
    let entries: [PeerReceiptEntry]
    var schemeOverride: ColorScheme? = nil
    var onDone: (() -> Void)? = nil

    @Environment(\.colorScheme) private var systemScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    private var effectiveScheme: ColorScheme { schemeOverride ?? systemScheme }

    var body: some View {
        ViewThatFits(in: .vertical) {
            content.fixedSize(horizontal: false, vertical: true)
            ScrollView { content }
        }
        .background(
            reduceTransparency
                ? AnyShapeStyle(UniSyncTokens.color("surface.floating", effectiveScheme))
                : AnyShapeStyle(.regularMaterial)
        )
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                DeliveryReceiptMark(state: state, scheme: effectiveScheme)
                Text("Delivery Receipts")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                Spacer(minLength: 8)
                Text(state.shortCountLabel)
                    .font(.system(.caption, design: .monospaced).weight(.semibold))
                    .monospacedDigit()
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Capsule())
            }

            Divider()
                .overlay(UniSyncTokens.color("border.subtle", effectiveScheme))

            if entries.isEmpty {
                Text(state.accessibilitySummary)
                    .font(.footnote)
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(entries) { entry in
                        HStack(spacing: 8) {
                            ZStack(alignment: .bottomTrailing) {
                                Image(systemName: entry.platformSymbol)
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                                    .frame(width: 24, height: 24)
                                    .background(UniSyncTokens.color("surface.overlay", effectiveScheme), in: Circle())
                                Circle()
                                    .fill(
                                        entry.online
                                            ? UniSyncTokens.color("status.success.solid", effectiveScheme)
                                            : UniSyncTokens.color("text.disabled", effectiveScheme)
                                    )
                                    .frame(width: 6, height: 6)
                                    .overlay(
                                        Circle().stroke(UniSyncTokens.color("surface.floating", effectiveScheme), lineWidth: 1)
                                    )
                            }
                            .accessibilityHidden(true)

                            VStack(alignment: .leading, spacing: 1) {
                                Text(entry.name)
                                    .font(.footnote.weight(.medium))
                                    .foregroundStyle(UniSyncTokens.color("text.primary", effectiveScheme))
                                    .lineLimit(1)
                                Text(entry.isSelf ? "This device" : "\(entry.platform) · \(entry.transportTitle)")
                                    .font(.caption2)
                                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                                    .lineLimit(1)
                            }

                            Spacer(minLength: 6)

                            HStack(spacing: 4) {
                                Image(systemName: entry.status.symbol)
                                    .font(.caption2)
                                    .accessibilityHidden(true)
                                Text(entry.status.label)
                                    .font(.caption2.weight(.semibold))
                                    .lineLimit(1)
                            }
                            .foregroundStyle(statusColor(for: entry.status))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 3)
                            .background(statusBackground(for: entry.status), in: Capsule())
                        }
                    }
                }
            }

            Divider()
                .overlay(UniSyncTokens.color("border.subtle", effectiveScheme))

            HStack {
                Text(footerSummary)
                    .font(.caption2)
                    .foregroundStyle(UniSyncTokens.color("text.tertiary", effectiveScheme))
                Spacer(minLength: 6)
                Text("E2EE")
                    .font(.system(.caption2, design: .monospaced).weight(.semibold))
                    .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
            }
        }
        .padding(14)
        .frame(minWidth: 268, idealWidth: 296, maxWidth: 340, alignment: .leading)
    }

    private var footerSummary: String {
        switch state.kind {
        case .all: "All eligible devices confirmed this revision"
        case .limit: "Tap Download or Keep Offline to pull"
        case .online: "Waiting for delivery confirmation"
        case .local: "Saved locally · pair devices to sync"
        }
    }

    private func statusColor(for status: PeerReceiptStatus) -> Color {
        switch status {
        case .origin: AccentPalette.indigo.fg(for: effectiveScheme)
        case .cached, .metadata: UniSyncTokens.color("status.success.fg", effectiveScheme)
        case .sleepingQueued, .gated, .unconfirmed: UniSyncTokens.color("text.secondary", effectiveScheme)
        case .onDemand: UniSyncTokens.color("status.warning.fg", effectiveScheme)
        }
    }

    private func statusBackground(for status: PeerReceiptStatus) -> Color {
        switch status {
        case .origin: AccentPalette.indigo.color("subtle", for: effectiveScheme)
        case .cached, .metadata: UniSyncTokens.color("e2ee.online.bg", effectiveScheme)
        case .sleepingQueued, .gated, .unconfirmed: UniSyncTokens.color("surface.overlay", effectiveScheme)
        case .onDemand: UniSyncTokens.color("e2ee.attention.bg", effectiveScheme)
        }
    }
}

struct DetectedEntityActionsBar: View {
    let entities: [DetectedEntity]
    let onCopy: (String, String) -> Void

    @EnvironmentObject private var appearance: UniSyncAppearance
    @Environment(\.colorScheme) private var scheme
    @Environment(\.openURL) private var openURL

    private var effectiveScheme: ColorScheme { appearance.effectiveScheme(for: scheme) }

    private var actionableEntities: [DetectedEntity] {
        entities.filter { entity in
            switch entity.kind {
            case .email, .phone, .jwt, .color:
                return true
            default:
                return false
            }
        }
    }

    var body: some View {
        if !actionableEntities.isEmpty {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(actionableEntities.prefix(4)) { entity in
                        entityChip(for: entity)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func entityChip(for entity: DetectedEntity) -> some View {
        switch entity.kind {
        case .email:
            Button {
                let target = entity.actionUrl ?? "mailto:\(entity.value)"
                if let url = URL(string: target) {
                    openURL(url)
                }
            } label: {
                UniSyncPill(text: entity.label, symbol: "envelope.fill", variant: .accent)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Email \(entity.value)")

        case .phone:
            Button {
                let digits = entity.value.filter { $0.isNumber || $0 == "+" }
                let target = entity.actionUrl ?? "tel:\(digits)"
                if let url = URL(string: target) {
                    openURL(url)
                }
            } label: {
                UniSyncPill(text: entity.label, symbol: "phone.fill", variant: .accent)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Call \(entity.value)")

        case .jwt:
            Button {
                onCopy(entity.metadata ?? entity.value, "Copied JWT summary")
            } label: {
                UniSyncPill(
                    text: entity.metadata ?? "JWT Token",
                    symbol: "key.viewfinder",
                    variant: .status("syncing")
                )
            }
            .buttonStyle(.plain)
            .accessibilityLabel("JWT claims: \(entity.metadata ?? entity.label)")

        case .color:
            let parsed = ParsedColor(entity.value)
            HStack(spacing: 4) {
                Button {
                    onCopy(parsed?.hex ?? entity.value, "Copied HEX")
                } label: {
                    UniSyncPill(text: parsed?.hex ?? entity.label, symbol: "eyedropper", variant: .neutral)
                }
                .buttonStyle(.plain)

                if let oklch = entity.metadata ?? parsed?.oklch {
                    Button {
                        onCopy(oklch, "Copied OKLCH")
                    } label: {
                        UniSyncPill(text: "OKLCH", symbol: "paintpalette", variant: .accent)
                    }
                    .buttonStyle(.plain)
                }
            }

        default:
            EmptyView()
        }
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
                        Text(accent.displayName)
                            .font(.caption2)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", effectiveScheme))
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, minHeight: 52)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(accent.displayName)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .sensoryFeedback(.selection, trigger: appearance.accent)
    }
}
