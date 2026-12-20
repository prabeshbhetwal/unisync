import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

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
    var peers: [CirclePeer] = []
    var localDeviceId: String? = nil
    var downloadPolicy: ClipboardDownloadPolicy = .iosDefault

    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var selectedFilter: FeedFilter = .all
    @State private var revealedIDs: Set<UUID> = []

    private let keyboardViews: [FeedFilter] = [.all, .codes, .pinned, .notes, .webContacts, .devDesign, .media, .files]

    private var activeAccent: AccentPalette {
        let raw = UniSyncSharedContainer.sharedDefaults().string(forKey: "appearance.accent") ?? ""
        return AccentPalette(rawValue: raw) ?? .indigo
    }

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
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", scheme))
                        .accessibilityHidden(true)
                        .frame(minWidth: 44, minHeight: 44)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Next keyboard")

                UniSyncLogoMark().frame(width: 22, height: 22)

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(keyboardViews) { view in
                            let selected = selectedFilter == view
                            Button {
                                withAnimation(USMotion.spring(reduceMotion: reduceMotion)) {
                                    selectedFilter = view
                                }
                            } label: {
                                Text(view.rawValue)
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 10)
                                    .frame(minHeight: 30)
                                    .foregroundStyle(
                                        selected
                                            ? activeAccent.onSolid(for: scheme)
                                            : UniSyncTokens.color("text.primary", scheme)
                                    )
                                    .background(
                                        selected
                                            ? activeAccent.solid(for: scheme)
                                            : UniSyncTokens.color("surface.raised", scheme),
                                        in: Capsule()
                                    )
                                    .overlay(
                                        Capsule().stroke(
                                            selected
                                                ? activeAccent.solid(for: scheme)
                                                : UniSyncTokens.color("border.subtle", scheme),
                                            lineWidth: 1
                                        )
                                    )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }

                Button(action: onPasteClipboard) {
                    Label("Capture", systemImage: "bolt.fill")
                        .labelStyle(.iconOnly)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(activeAccent.fg(for: scheme))
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Capture clipboard")
            }

            if !hasFullAccess {
                VStack(spacing: 6) {
                    Label("Allow Full Access", systemImage: "lock.shield")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                    Text("Enable Allow Full Access in iOS Settings → Keyboards → UniSync to insert synced clipboard items.")
                        .font(.footnote)
                        .foregroundStyle(UniSyncTokens.color("text.secondary", scheme))
                        .multilineTextAlignment(.center)
                }
                .padding(14)
                .frame(maxWidth: .infinity)
                .background(
                    UniSyncTokens.color("surface.raised", scheme),
                    in: RoundedRectangle(cornerRadius: 12, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(UniSyncTokens.color("border.subtle", scheme), lineWidth: 1)
                )
            } else {
                ScrollView {
                    LazyVGrid(
                        columns: [
                            GridItem(.flexible(), spacing: 8),
                            GridItem(.flexible(), spacing: 8),
                        ],
                        spacing: 8
                    ) {
                        ForEach(visibleItems) { item in
                            let receiptState = item.deliveryReceiptState(
                                peers: peers,
                                localDeviceId: localDeviceId,
                                downloadPolicy: downloadPolicy
                            )
                            if let otp = item.otpInfo {
                                keyboardOtpCard(item: item, otp: otp, receiptState: receiptState)
                            } else {
                                keyboardClipCard(item: item, receiptState: receiptState)
                            }
                        }
                    }
                }
            }
        }
        .padding(8)
        .background(UniSyncTokens.color("surface.canvas", scheme))
    }

    @ViewBuilder
    private func keyboardClipCard(item: PasteItem, receiptState: DeliveryReceiptState) -> some View {
        let insertPayload = keyboardInsertPayload(for: item)
        let actionLabel = keyboardActionLabel(for: item)
        let parsedColor = item.type == .color ? ParsedColor(item.text) : nil

        Button {
            onInsertText(insertPayload)
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 5) {
                    if let parsedColor {
                        Circle()
                            .fill(parsedColor.color)
                            .frame(width: 10, height: 10)
                            .overlay(Circle().stroke(UniSyncTokens.color("border.default", scheme), lineWidth: 0.75))
                    } else {
                        Image(systemName: item.type.symbol)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(UniSyncTokens.color("contentType.\(item.type.token)", scheme))
                            .accessibilityHidden(true)
                    }
                    Text(item.type == .code ? (item.codeLanguage?.lowercased() ?? "code") : item.resolvedSmartLens.title)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.secondary", scheme))
                        .lineLimit(1)
                    Spacer(minLength: 2)
                }

                if item.type == .image, let data = item.data, let uiImage = UIImage(data: data) {
                    HStack(spacing: 6) {
                        Image(uiImage: uiImage)
                            .resizable()
                            .scaledToFill()
                            .frame(width: 28, height: 28)
                            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                        Text(item.ocrText?.isEmpty == false ? (item.ocrText ?? "") : (item.fileName ?? "Image"))
                            .font(.caption)
                            .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                            .lineLimit(2)
                    }
                } else {
                    Text(item.type == .file ? (item.fileName ?? item.text) : item.text)
                        .font(
                            item.type == .code || item.type == .color
                                ? .system(.caption, design: .monospaced).weight(.medium)
                                : .footnote
                        )
                        .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                }

                Spacer(minLength: 0)

                HStack(spacing: 4) {
                    Text(actionLabel)
                        .font(.system(.caption2, design: .monospaced).weight(.semibold))
                        .foregroundStyle(
                            receiptState.kind == .limit
                                ? UniSyncTokens.color("status.warning.fg", scheme)
                                : activeAccent.fg(for: scheme)
                        )
                        .lineLimit(1)
                    Spacer(minLength: 2)
                    DeliveryReceiptBadge(
                        state: receiptState,
                        schemeOverride: scheme,
                        interactive: false
                    )
                }
            }
            .frame(maxWidth: .infinity, minHeight: 74, alignment: .leading)
            .padding(9)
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
        .accessibilityLabel("\(item.resolvedSmartLens.title), \(actionLabel)")
    }

    @ViewBuilder
    private func keyboardOtpCard(item: PasteItem, otp: OtpInfo, receiptState: DeliveryReceiptState) -> some View {
        let masked = maskOtpsByDefault && !revealedIDs.contains(item.id)
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let countdown = item.formattedOtpCountdown(at: context.date) ?? "5:00"
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 4) {
                    Image(systemName: "key.fill")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(activeAccent.fg(for: scheme))
                        .accessibilityHidden(true)
                    Text(otp.displayServiceName)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("text.primary", scheme))
                        .lineLimit(1)
                    Spacer(minLength: 2)
                    Text(countdown)
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", scheme))
                }

                HStack(spacing: 4) {
                    Button {
                        onInsertText(otp.normalizedCode)
                        if let onBurnOtp {
                            onBurnOtp(item)
                        }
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
                            .accessibilityHidden(true)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(masked ? "Reveal code" : "Mask code")
                }

                HStack(spacing: 4) {
                    Text(onBurnOtp != nil ? "Fill & Burn" : "Insert OTP")
                        .font(.system(.caption2, design: .monospaced).weight(.semibold))
                        .foregroundStyle(UniSyncTokens.color("status.success.fg", scheme))
                        .lineLimit(1)
                    Spacer(minLength: 2)
                    DeliveryReceiptBadge(
                        state: receiptState,
                        schemeOverride: scheme,
                        interactive: false
                    )
                }
            }
            .frame(maxWidth: .infinity, minHeight: 74, alignment: .leading)
            .padding(9)
            .background(
                UniSyncTokens.color("surface.raised", scheme),
                in: RoundedRectangle(cornerRadius: 12, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(activeAccent.color("border", for: scheme), lineWidth: 1.25)
            )
        }
    }

    private func keyboardInsertPayload(for item: PasteItem) -> String {
        switch item.type {
        case .url:
            return item.cleanURLString ?? item.text
        case .image:
            if let ocr = item.ocrText, !ocr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return ocr
            }
            return item.fileName ?? item.text
        case .color:
            return ParsedColor(item.text)?.hex ?? item.text
        case .file:
            return item.fileName ?? item.text
        case .plainText:
            return item.prettyPrintedJSON() ?? item.text
        default:
            return item.text
        }
    }

    private func keyboardActionLabel(for item: PasteItem) -> String {
        switch item.type {
        case .url:
            return item.hasCleanableTrackingURL ? "Clean URL" : "Insert Link"
        case .color:
            return "Insert HEX"
        case .code:
            return "Paste Code"
        case .image:
            return (item.ocrText?.isEmpty == false) ? "Insert OCR" : "Image Name"
        case .file:
            return item.cached ? "Insert Name" : "On demand"
        case .richHtml:
            return "Insert Text"
        case .plainText:
            if item.decodedJWT() != nil { return "Insert JWT" }
            if item.prettyPrintedJSON() != nil { return "Pretty JSON" }
            return "Insert"
        }
    }
}
