import SwiftUI

// Host in UIInputViewController; the host supplies data and textDocumentProxy callbacks.
struct KeyboardExtensionView: View {
    let items: [PasteItem]
    let hasFullAccess: Bool
    let onInsertText: (String) -> Void
    let onNextKeyboard: () -> Void
    let onPasteClipboard: () -> Void
    var onBurnOtp: ((PasteItem) -> Void)? = nil
    var onDismissOtp: ((PasteItem) -> Void)? = nil
    var maskOtpsByDefault: Bool = false

    @Environment(\.colorScheme) private var scheme
    @State private var selectedFilter: FeedFilter = .all
    @State private var revealedIDs: Set<UUID> = []

    private let keyboardViews: [FeedFilter] = [.all, .codes, .pinned, .notes, .webContacts, .devDesign]

    private var visibleItems: [PasteItem] {
        let now = Date()
        return items.filter { item in
            if item.isOtp && item.isOtpExpired(at: now) { return false }
            return selectedFilter.matches(item)
        }
    }

    var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                Button(action: onNextKeyboard) {
                    Image(systemName: "globe")
                        .accessibilityHidden(true)
                        .frame(minWidth: 44, minHeight: 44)
                }
                .accessibilityLabel("Next keyboard")
                UniSyncLogoMark().frame(width: 24, height: 24)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(keyboardViews) { view in
                            let selected = selectedFilter == view
                            Button {
                                selectedFilter = view
                            } label: {
                                Text(view.rawValue)
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 10)
                                    .frame(minHeight: 30)
                                    .foregroundStyle(
                                        selected
                                            ? Color.white
                                            : UniSyncTokens.color("text.primary", scheme)
                                    )
                                    .background(
                                        selected
                                            ? AccentPalette.teal.solid(for: scheme)
                                            : UniSyncTokens.color("surface.raised", scheme),
                                        in: Capsule()
                                    )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                Button("Paste", action: onPasteClipboard)
                    .font(.caption.weight(.semibold))
                    .frame(minWidth: 44, minHeight: 44)
            }
            if !hasFullAccess {
                Text("Allow Full Access in keyboard settings to use shared clipboard history.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .padding(12)
            } else {
                ScrollView {
                    LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 8) {
                        ForEach(visibleItems) { item in
                            if let otp = item.otpInfo {
                                keyboardOtpCard(item: item, otp: otp)
                            } else {
                                Button { onInsertText(item.text) } label: {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Label(item.resolvedSmartLens.title, systemImage: item.resolvedSmartLens.symbol)
                                            .font(.caption2.weight(.semibold))
                                            .foregroundStyle(UniSyncTokens.color("contentType.\(item.type.token)", scheme))
                                            .lineLimit(1)
                                        Text(item.text)
                                            .font(item.type == .code ? .system(.caption, design: .monospaced) : .footnote)
                                            .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                                            .lineLimit(2)
                                    }
                                    .frame(maxWidth: .infinity, minHeight: 60, alignment: .leading)
                                    .padding(8)
                                    .background(
                                        UniSyncTokens.color("surface.raised", scheme),
                                        in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                                            .stroke(UniSyncTokens.color("border.subtle", scheme), lineWidth: 1)
                                    )
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
            }
        }
        .padding(8)
        .background(UniSyncTokens.color("surface.base", scheme))
    }

    @ViewBuilder
    private func keyboardOtpCard(item: PasteItem, otp: OtpInfo) -> some View {
        let masked = maskOtpsByDefault && !revealedIDs.contains(item.id)
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let countdown = item.formattedOtpCountdown(at: context.date) ?? "5:00"
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 4) {
                    Image(systemName: "key.fill")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(AccentPalette.teal.fg(for: scheme))
                    Text(otp.displayServiceName)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                        .lineLimit(1)
                    Spacer(minLength: 2)
                    Text(countdown)
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("status.info.fg", scheme))
                }
                HStack(spacing: 4) {
                    Button {
                        onInsertText(otp.normalizedCode)
                    } label: {
                        Text(masked ? otp.maskedDisplayCode : otp.formattedDisplayCode)
                            .font(.system(.callout, design: .monospaced).weight(.bold))
                            .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.plain)

                    Button {
                        if revealedIDs.contains(item.id) {
                            revealedIDs.remove(item.id)
                        } else {
                            revealedIDs.insert(item.id)
                        }
                    } label: {
                        Image(systemName: masked ? "eye" : "eye.slash")
                            .font(.caption2)
                            .foregroundStyle(UniSyncTokens.color("text.secondary", scheme))
                            .frame(width: 28, height: 28)
                    }
                    .buttonStyle(.plain)
                }
                HStack(spacing: 6) {
                    Text(otp.channel.title)
                        .font(.caption2)
                        .foregroundStyle(UniSyncTokens.color("text.tertiary", scheme))
                    Spacer()
                    if let onBurnOtp {
                        Button("Burn") { onBurnOtp(item) }
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("status.danger.fg", scheme))
                            .buttonStyle(.plain)
                    }
                }
            }
            .frame(maxWidth: .infinity, minHeight: 68, alignment: .leading)
            .padding(8)
            .background(
                UniSyncTokens.color("surface.raised", scheme),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(AccentPalette.teal.color("border", for: scheme), lineWidth: 1.25)
            )
        }
    }
}
