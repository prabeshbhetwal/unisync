import SwiftUI

// Host in UIInputViewController; the host supplies data and textDocumentProxy callbacks.
struct KeyboardExtensionView: View {
    let items: [PasteItem]
    let hasFullAccess: Bool
    let onInsertText: (String) -> Void
    let onNextKeyboard: () -> Void
    let onPasteClipboard: () -> Void
    @Environment(\.colorScheme) private var scheme
    @State private var pinnedOnly = false

    var body: some View {
        VStack(spacing: 8) {
            HStack(spacing: 8) {
                Button(action: onNextKeyboard) {
                    Image(systemName: "globe")
                        .accessibilityHidden(true)
                        .frame(minWidth: 44, minHeight: 44)
                }
                .accessibilityLabel("Next keyboard")
                UniSyncLogoMark().frame(width: 26, height: 26)
                Picker("Items", selection: $pinnedOnly) {
                    Text("Recent").tag(false)
                    Text("Pinned").tag(true)
                }
                .pickerStyle(.segmented)
                Button("Paste", action: onPasteClipboard)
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
                        ForEach(items.filter { !pinnedOnly || $0.pinned }) { item in
                            Button { onInsertText(item.text) } label: {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(item.type.title)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(UniSyncTokens.color("contentType.\(item.type.token)", scheme))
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
        .padding(8)
        .background(UniSyncTokens.color("surface.base", scheme))
    }
}
